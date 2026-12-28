use proc_macro as pm;
use proc_macro2::Span;
use quote::quote;
use syn::parse::ParseStream;
use syn::parse2;
use syn::{Attribute, Fields, Ident, ItemStruct, LitStr, Token};

pub fn component_impl(attr: pm::TokenStream, item: pm::TokenStream) -> pm::TokenStream {
    // Parse this #[component("my-tag")]) for a struct
    let html_tag_ts = proc_macro2::TokenStream::from(attr.clone());
    let tag_lit = match parse2::<LitStr>(html_tag_ts) {
        Ok(lit) => lit,
        Err(err) => return err.to_compile_error().into(),
    };

    if tag_lit.value().is_empty() {
        return syn::Error::new_spanned(
            &tag_lit,
            "expected a tag name or component: #[component(\"example-component-tag\")]",
        )
        .to_compile_error()
        .into();
    }

    // Parse the annotated item as a struct
    let component_struct_ts = proc_macro2::TokenStream::from(item.clone());
    let component_struct_item = match syn::parse2::<ItemStruct>(component_struct_ts.clone()) {
        Ok(s) => s,
        Err(_) => {
            return syn::Error::new_spanned(
                component_struct_ts,
                "the #[component] attribute can only be applied to structs",
            )
            .to_compile_error()
            .into();
        }
    };

    let struct_ident = &component_struct_item.ident;
    let emitted_struct_item = sanitize_component_struct(&component_struct_item);

    let create_class_js = format!("createComponentClass{}", struct_ident);
    let init_self_js = format!("initSelf{}", struct_ident);
    let attach_js = format!("attachComponent{}", struct_ident);
    let detach_js = format!("detachComponent{}", struct_ident);
    let observed_js = format!("observedComponentAttribute{}", struct_ident);
    let changed_js = format!("changedComponentAttribute{}", struct_ident);
    let validate_attribute_js = format!("validateAttribute{}", struct_ident);

    let create_class_js_indent = Ident::new(&create_class_js, Span::call_site());
    let init_self_js_ident = Ident::new(&init_self_js, Span::call_site());

    let create_js_class_fn = create_class(
        create_class_js_indent,
        tag_lit.clone(),
        init_self_js.as_str(),
        attach_js.as_str(),
        detach_js.as_str(),
        observed_js.as_str(),
        changed_js.as_str(),
        validate_attribute_js.as_str(),
    );

    let rs_self = gen_rust_self(component_struct_item.clone(), init_self_js_ident);
    let attach_fn = attach_quote(&attach_js, struct_ident);
    let detach_fn = detach_quote(&detach_js, struct_ident);
    let observed_fn = observed_quote(&observed_js, struct_ident);
    let changed_fn = changed_quote(&changed_js, struct_ident);
    let component_impl = component_impl_quote(struct_ident);
    let component_methods = create_component(&component_struct_item, &tag_lit);
    let validate_attribute_fn = validate_attribute_quote(&validate_attribute_js, struct_ident);

    let expanded = quote! {
        #[allow(dead_code, unreachable_code)]
        #emitted_struct_item
        #component_impl
        #component_methods

        #create_js_class_fn

        #rs_self

        #attach_fn
        #detach_fn
        #observed_fn
        #changed_fn
        #validate_attribute_fn
    };

    expanded.into()
}

fn sanitize_component_struct(struct_item: &ItemStruct) -> ItemStruct {
    let mut sanitized = struct_item.clone();
    sanitized.attrs.push(syn::parse_quote!(#[derive(Default)]));

    if let Fields::Named(fields) = &mut sanitized.fields {
        for field in &mut fields.named {
            field
                .attrs
                .retain(|attr| !has_attribute_marker(attr) && !has_getter_marker(attr));
        }
    }

    sanitized
}

fn attach_quote(atach_state_js_fn: &str, struct_name: &Ident) -> proc_macro2::TokenStream {
    let js_callback_ident = Ident::new(atach_state_js_fn, Span::call_site());
    let rs_name_str = from_pascal_to_snake(atach_state_js_fn);
    let rs_name_ident = Ident::new(&rs_name_str, Span::call_site());
    let component_name = Ident::new(&format!("{}Component", struct_name), Span::call_site());

    let expanded = quote! {
        #[callback(#js_callback_ident)]
        fn #rs_name_ident(id: String) {
            if let Some(component) = #component_name::get_component(&id) {
                component.connected();
            } else {
                ::gloo::console::error!("Component id not found in connect.", id.clone());
            }
        }
    };

    expanded
}

fn detach_quote(detach_state_js_fn: &str, struct_name: &Ident) -> proc_macro2::TokenStream {
    let js_callback_ident = Ident::new(detach_state_js_fn, Span::call_site());
    let rs_name_str = from_pascal_to_snake(detach_state_js_fn);
    let rs_name_ident = Ident::new(&rs_name_str, Span::call_site());

    let store_name_str = store_name(struct_name);
    let store_ident = Ident::new(&store_name_str, Span::call_site());
    let component_name = Ident::new(&format!("{}Component", struct_name), Span::call_site());

    let expanded = quote! {
        #[callback(#js_callback_ident)]
        fn #rs_name_ident(wasm_id: String) {
            if let Some(component) = #component_name::get_component(&wasm_id) {
                component.disconnected();
        #store_ident.with(|store| {
                    store.borrow_mut().remove(&wasm_id);
                });
            } else {
                ::gloo::console::error!("Component id not found in disconnected.", wasm_id.clone());
            }
        }
    };

    expanded
}

fn validate_attribute_quote(
    validate_attribute_js: &str,
    struct_name: &Ident,
) -> proc_macro2::TokenStream {
    let js_callback_ident = Ident::new(validate_attribute_js, Span::call_site());
    let rs_name_str = from_pascal_to_snake(validate_attribute_js);
    let rs_name_ident = Ident::new(&rs_name_str, Span::call_site());
    let component_name = Ident::new(&format!("{}Component", struct_name), Span::call_site());

    let expanded = quote! {
        #[callback(#js_callback_ident)]
        fn #rs_name_ident(wasm_id: String, name: String, value: String) -> bool {
            if let Some(component) = #component_name::get_component(&wasm_id) {
                return component.is_valid_attribute(name.as_str(), value.as_str());
            }

            ::gloo::console::error!("No component found for", wasm_id.clone());
            false
        }
    };

    expanded
}

fn component_impl_quote(struct_name: &Ident) -> proc_macro2::TokenStream {
    let snake_name = from_pascal_to_snake(&struct_name.to_string());
    let init_fn = format!("{}_init_component", snake_name);
    let init_component_fn = Ident::new(&init_fn, struct_name.span());

    let expanded = quote! {
        ::inventory::submit! {
            InitComponentFn(#init_component_fn)
        }

        pub fn #init_component_fn() {
        }
    };

    expanded
}

fn changed_quote(changed_state_js_fn: &str, struct_name: &Ident) -> proc_macro2::TokenStream {
    let js_callback_ident = Ident::new(changed_state_js_fn, Span::call_site());
    let rs_name_str = from_pascal_to_snake(changed_state_js_fn);
    let rs_name_ident = Ident::new(&rs_name_str, Span::call_site());
    let component_name = Ident::new(&format!("{}Component", struct_name), Span::call_site());

    let expanded = quote! {
        #[callback(#js_callback_ident)]
        fn #rs_name_ident(element_id: String, key: String, from: String, to: String) {
            if let Some(component) = #component_name::get_component(&element_id) {
                let name = key.as_str();
                component.internal_attributes_update(name, &from, &to);
                component.attribute_changed(name, &from, &to);
            } else {
                ::gloo::console::error!("Component id not found in changed attribute.", element_id.clone());
            }
        }
    };

    expanded
}

fn observed_quote(observed_js_fn: &str, struct_name: &Ident) -> proc_macro2::TokenStream {
    let js_callback_ident = Ident::new(observed_js_fn, Span::call_site());
    let rs_name_str = from_pascal_to_snake(observed_js_fn);
    let rs_name_ident = Ident::new(&rs_name_str, Span::call_site());
    let component_name = Ident::new(&format!("{}Component", struct_name), Span::call_site());

    let expanded = quote! {
        #[callback(#js_callback_ident)]
        fn #rs_name_ident() -> &'static [&'static str] {
            #component_name::observed_attributes()
        }
    };

    expanded
}

fn store_name(struct_name: &Ident) -> String {
    let store_name = from_pascal_to_snake(&struct_name.to_string()).to_uppercase() + "_COMPONENTS";
    store_name
}

fn from_pascal_to_snake(fn_name: &str) -> String {
    let mut result = String::new();

    for (i, c) in fn_name.chars().enumerate() {
        if c.is_uppercase() {
            if i != 0 {
                result.push('_');
            }

            result.extend(c.to_lowercase());
        } else {
            result.push(c);
        }
    }

    result
}

fn struct_name_to_shouty_snake(struct_name: &Ident) -> String {
    from_pascal_to_snake(&struct_name.to_string()).to_uppercase()
}

fn gen_rust_self(struct_item: ItemStruct, js_name: Ident) -> proc_macro2::TokenStream {
    let struct_ident = &struct_item.ident;
    let store_name_str = store_name(struct_ident);
    let store_ident = Ident::new(&store_name_str, Span::call_site());

    let struct_name_str = struct_ident.to_string();
    let var_name_str = from_pascal_to_snake(struct_name_str.as_str());
    let var_ident = Ident::new(&var_name_str, Span::call_site());

    let rust_name = format!(
        "init_component_self_{}",
        from_pascal_to_snake(struct_name_str.as_str())
    );

    let mut kebab_case_name = from_pascal_to_snake(struct_name_str.as_str());
    kebab_case_name = kebab_case_name.replace("_", "-");

    let rust_ident = Ident::new(&rust_name, Span::call_site());
    let struct_ref_container =
        Ident::new(&format!("{}RefContainer", struct_ident), Span::call_site());

    let expanded = quote! {
        #[callback(#js_name)]
        #[allow(non_snake_case)]
        pub fn #rust_ident(current_id: String) -> String {  // init_component_state_struct_name, returns id for the instance of the element
            let #var_ident = #struct_ident::default();

            let key = if current_id.is_empty() {
                let component_counter = ::kaja_web::NEXT_COMPONENT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("{}-{}", #kebab_case_name, component_counter)
            } else {
                current_id
            };

            let component = std::rc::Rc::new(std::cell::RefCell::new(#struct_ref_container {
                id: key.clone(),
                attribute_values: std::rc::Rc::new(std::cell::RefCell::new(#var_ident)),
            }));

            #store_ident.with(|store| {
                store.borrow_mut().insert(key.clone(), component);
            });

            key
        }
    };

    expanded
}

fn create_class(
    class_creator: Ident,
    tag: LitStr,
    init_self_fn: &str,
    attach_state_fn: &str,
    detach_state_fn: &str,
    observed_fn: &str,
    change_fn: &str,
    validate_attribute_fn: &str,
) -> proc_macro2::TokenStream {
    let name_str_lit = LitStr::new(&class_creator.to_string(), Span::call_site());

    let expanded = quote! {
        ::inventory::submit! {
            InitComponentFn(#class_creator)
        }

        #[allow(non_snake_case)]
        pub fn #class_creator() { // createComponentTheStructName
        let component_name = #name_str_lit;
            let tag_name = #tag;

            let js_init = String::from(
                r#"
                        return class extends HTMLElement {
                            constructor() {
                                super();
                                let currentId = this.getAttribute("id");

                                if (currentId === null) {
                                    currentId = "";
                                }

                                let resolvedId = __INIT_SELF_CALLBACK(currentId);

                                if (!currentId) {
                                    this.setAttribute("id", resolvedId);
                                }
                            }

                            connectedCallback() {
                                let componentId = this.getAttribute("id");
                                __ATTACH_CALLBACK(componentId);
                            }

                            disconnectedCallback() {
                                let componentId = this.getAttribute("id");
                                __DETACH_CALLBACK(componentId);
                            }

                            attributeChangedCallback(name, oldValue, newValue) {
                                let componentId = this.getAttribute("id");
                                __ATTRIBUTE_CHANGED_CALLBACK(componentId, name, oldValue === null ? "" : String(oldValue), newValue === null ? "" : String(newValue));
                            }

                            static get observedAttributes() {
                                return __OBSERVED_CALLBACK();
                            }

                            setAttribute(name, value) {
                                let componentId = this.getAttribute("id");

                                if (name === "id" || !componentId) {
                                    return super.setAttribute(name, value);
                                }

                                let valAsStr = String(value);

                                if (!__VALIDATE_ATTRIBUTE(componentId, name, valAsStr)) {
                                    throw new TypeError(`"${value}" is not a valid value for "${name}"`);
                                }

                                return super.setAttribute(name, value);
                            }
                        }
                "#,
            );

            let js_init_with_state = js_init;
            let js_init_with_state = js_init_with_state.replace("__INIT_SELF_CALLBACK", #init_self_fn);
            let js_init_with_state = js_init_with_state.replace("__ATTACH_CALLBACK", #attach_state_fn);
            let js_init_with_state = js_init_with_state.replace("__DETACH_CALLBACK", #detach_state_fn);
            let js_init_with_state = js_init_with_state.replace("__ATTRIBUTE_CHANGED_CALLBACK", #change_fn);
            let js_init_with_state = js_init_with_state.replace("__OBSERVED_CALLBACK", #observed_fn);
            let js_init_with_state = js_init_with_state.replace("__VALIDATE_ATTRIBUTE", #validate_attribute_fn);

            let component = js_sys::Function::new_no_args(js_init_with_state.as_str());

            let class = component.call0(&JsValue::NULL);

            if class.is_err() {
                ::gloo::console::error!("Failed to register class for {}", #tag);
                return;
            }

            let class_fn = class.unwrap();
            let registry = web_sys::window().unwrap().custom_elements();
            let result = registry.define(#tag, &class_fn.unchecked_into());

            if result.is_err() {
                ::gloo::console::error!("Failed to register component", #tag);
            }
        }
    };

    expanded
}

fn has_attribute_marker(attr: &Attribute) -> bool {
    attr.path().is_ident("attribute")
}

fn has_getter_marker(attr: &Attribute) -> bool {
    attr.path().is_ident("getter")
}

fn is_option(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == "Option"))
}

/// Parses `#[attribute]`, `#[attribute("name")]`, `#[attribute(getter)]` or `#[attribute("name", getter)]`.
fn parse_attribute_args(attr: &Attribute) -> (Option<String>, bool) {
    attr.parse_args_with(|input: ParseStream| {
        let mut name = None;
        let mut getter = false;

        while !input.is_empty() {
            if input.peek(LitStr) {
                name = Some(input.parse::<LitStr>()?.value());
            } else {
                let ident: Ident = input.parse()?;
                if ident == "getter" {
                    getter = true;
                } else {
                    return Err(syn::Error::new_spanned(ident, "expected `getter`"));
                }
            }

            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }

        Ok((name, getter))
    })
    .unwrap_or((None, false))
}

fn attribute_name_for_field(field: &syn::Field) -> Option<(String, bool)> {
    let field_name = field.ident.as_ref()?.to_string();
    let mut has_attribute = false;
    let mut explicit_name: Option<String> = None;
    let mut has_getter = false;

    for attr in &field.attrs {
        if has_getter_marker(attr) {
            has_getter = true;
            continue;
        }

        if !has_attribute_marker(attr) {
            continue;
        }

        has_attribute = true;

        let (custom_name, getter) = parse_attribute_args(attr);
        if custom_name.is_some() {
            explicit_name = custom_name;
        }
        has_getter |= getter;
    }

    let name = if let Some(name) = explicit_name {
        name
    } else if has_attribute {
        field_name
    } else {
        return None;
    };

    Some((name, has_getter))
}

/// Generates `set_<field>` and `get_<field>` only when `#[getter]` is present.
fn attribute_accessor_quote(
    struct_ident: &Ident,
    field_ident: &Ident,
    field_ty: &syn::Type,
    attribute_name: &str,
    has_getter: bool,
) -> proc_macro2::TokenStream {
    if !has_getter {
        return quote! {};
    }

    let setter_ident = Ident::new(&format!("set_{}", field_ident), field_ident.span());
    let getter_ident = Ident::new(&format!("get_{}", field_ident), field_ident.span());

    let getter = if is_option(field_ty) {
        quote! {
            fn #getter_ident(&self) -> #field_ty {
                self.borrow().#field_ident.clone()
            }
        }
    } else {
        quote! {
            fn #getter_ident(&self) -> Option<#field_ty> {
                Some(self.borrow().#field_ident.clone())
            }
        }
    };

    quote! {
        fn #setter_ident(&self, value: #field_ty) {
            let Some(attribute_value) = #struct_ident::to_attribute_string(&value) else {
                ::gloo::console::error!("Failed to serialize attribute:", #attribute_name);
                return;
            };

            if self.set_attribute_string(#attribute_name, &attribute_value).is_err() {
                ::gloo::console::error!("Failed to set attribute:", #attribute_name);
            }
        }

        #getter
    }
}

fn create_component(struct_item: &ItemStruct, tag_lit: &LitStr) -> proc_macro2::TokenStream {
    let struct_ident = &struct_item.ident;
    let struct_ref_container =
        Ident::new(&format!("{}RefContainer", struct_ident), Span::call_site());
    let component_ident = Ident::new(&format!("{}Component", struct_ident), Span::call_site());

    let store_name_str = store_name(struct_ident);
    let store_ident = Ident::new(&store_name_str, Span::call_site());
    let observed_attributes_const = Ident::new(
        &format!(
            "{}_OBSERVED_ATTRIBUTES",
            struct_name_to_shouty_snake(struct_ident)
        ),
        Span::call_site(),
    );

    let (setter_arms, getter_arms, validator_arms, observed_attributes, attribute_accessors) =
        match &struct_item.fields {
            Fields::Named(fields) => {
                let attribute_fields: Vec<_> = fields
                    .named
                    .iter()
                    .filter_map(|field| {
                        let field_ident = field.ident.as_ref()?;
                        let (attribute_name, has_getter) = attribute_name_for_field(field)?;
                        Some((field_ident, &field.ty, attribute_name, has_getter))
                    })
                    .collect();

                let setter_arms = attribute_fields.iter().map(
                |(field_ident, field_ty, attribute_name, _)| {
                    quote! {
                        #attribute_name => {
                            self.#field_ident = Self::parse_attribute_value::<#field_ty>(value)?;
                        }
                    }
                },
            );

                let getter_arms =
                    attribute_fields
                        .iter()
                        .map(|(field_ident, _, attribute_name, _)| {
                            quote! {
                                #attribute_name => Self::to_attribute_string(&self.#field_ident)
                            }
                        });

                let validator_arms =
                    attribute_fields
                        .iter()
                        .map(|(_, field_ty, attribute_name, _)| {
                            quote! {
                                #attribute_name => {
                                    let _: #field_ty = Self::parse_attribute_value(value)?;
                                }
                            }
                        });

                let observed_attributes =
                    attribute_fields.iter().map(|(_, _, attribute_name, _)| {
                        let field_name = LitStr::new(attribute_name, Span::call_site());
                        quote! { #field_name }
                    });

                let attribute_accessors = attribute_fields.iter().map(
                    |(field_ident, field_ty, attribute_name, has_getter)| {
                        attribute_accessor_quote(
                            struct_ident,
                            field_ident,
                            field_ty,
                            attribute_name,
                            *has_getter,
                        )
                    },
                );

                (
                    quote! { #(#setter_arms,)* },
                    quote! { #(#getter_arms,)* },
                    quote! { #(#validator_arms,)* },
                    quote! { #(#observed_attributes,)* },
                    quote! { #(#attribute_accessors)* },
                )
            }
            _ => (quote! {}, quote! {}, quote! {}, quote! {}, quote! {}),
        };

    let struct_name_lit = LitStr::new(&struct_ident.to_string(), Span::call_site());
    let vis = &struct_item.vis;

    let expanded = quote! {
        thread_local! {
            static #store_ident: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<std::cell::RefCell<#struct_ref_container>>>> =
                std::cell::RefCell::new(std::collections::HashMap::new());
        }

        impl ::kaja_web::ComponentTag for #component_ident {
            fn get_tag_name() -> &'static str {
                return #tag_lit;
            }

            fn get_component(id: &str) -> Option<#component_ident> {
                #component_ident::get_component(&id)
            }

            fn get_id(&self) -> String {
                self.get_id()
            }
        }

        impl #struct_ident {
            fn set_test_attribute(&mut self, name: &str, value: &str) {
                let _ = self.try_set_test_attribute(name, value);
            }

            #[allow(unreachable_code)]
            fn try_set_test_attribute(&mut self, name: &str, value: &str) -> std::result::Result<(), kaja_web::Error> {
                match name {
                    #setter_arms
                    _ => {
                        ::gloo::console::error!("No field", name, "in", #struct_name_lit, "can't set it to", value);
                        return Err(kaja_web::Error::new("Component attribute is missing or not tagged with #[attribute]"));
                    }
                }

                Ok(())
            }

            #[allow(unreachable_code)]
            fn validate_test_attribute(&self, name: &str, value: &str) -> std::result::Result<(), kaja_web::Error> {
                match name {
                    #validator_arms
                    _ => {
                        // no validation for unknown attributes, assume it's valid
                    }
                }

                Ok(())
            }

            fn try_get_attribute(&self, name: &str) -> Option<String> {
                match name {
                    #getter_arms
                    _ => {
                        ::gloo::console::error!("No field", name, "in", #struct_name_lit, "can't get it");
                        None
                    }
                }
            }

            fn get_attribute(&self, name: &str) -> Option<String> {
                self.try_get_attribute(name)
            }

            fn parse_attribute_value<T: ::kaja_web::serde::de::DeserializeOwned>(value: &str) -> std::result::Result<T, kaja_web::Error> {
                if let Ok(parsed) = ::kaja_web::serde_json::from_str::<T>(value) {
                    return Ok(parsed);
                }

                let encoded = ::kaja_web::serde_json::to_string(value);

                if encoded.is_err() {
                    return Err(kaja_web::Error::Attribute("Attribute serialization failed.".into()));
                }

                let encoded = encoded.unwrap();
                match ::kaja_web::serde_json::from_str::<T>(&encoded) {
                    Ok(value) => Ok(value),
                    Err(_) => Err(kaja_web::Error::Attribute(
                        "Attribute parsing failed.".into(),
                    )),
                }
            }

            fn to_attribute_string<T: ::kaja_web::serde::Serialize>(value: &T) -> Option<String> {
                let json = ::kaja_web::serde_json::to_string(value).ok()?;

                if let Ok(as_string) = ::kaja_web::serde_json::from_str::<String>(&json) {
                    Some(as_string)
                } else {
                    Some(json)
                }
            }
        }

        #[derive(Default)]
        struct #struct_ref_container {
            id: String,
            attribute_values: std::rc::Rc<std::cell::RefCell<#struct_ident>>,
        }

        impl #struct_ref_container {
            fn create_component(id: &str) {
                let handle = std::rc::Rc::new(std::cell::RefCell::new(#struct_ref_container {
                    id: id.to_string(),
                    attribute_values: std::rc::Rc::new(std::cell::RefCell::new(#struct_ident::default())),
                }));

                Self::register_component(handle.clone());
                let component = #component_ident::get_component(&id);

                if component.is_none() {
                    ::gloo::console::error!("Failed to register component.");
                    return;
                }

                let component_impl = component.unwrap();
                component_impl.connected();
            }

            fn register_component(component: std::rc::Rc<std::cell::RefCell<#struct_ref_container>>) {
                let id = component.borrow().id.clone();

                #store_ident.with(|components| {
                    components.borrow_mut().insert(id, component);
                });
            }
        }

        static #observed_attributes_const: &[&str] = &[#observed_attributes];

        #[derive(Default)]
        #vis struct #component_ident {
            handle: std::rc::Rc<std::cell::RefCell<#struct_ref_container>>,
            attribute_values: std::rc::Rc<std::cell::RefCell<#struct_ident>>,
        }

        impl #component_ident {
            fn get_component(id: &str) -> Option<#component_ident> {
                let handle = #store_ident.with(|components| components.borrow().get(id).cloned());

                if !handle.is_some() {
                    return None;
                }

                let handle = handle.unwrap();
                let attribute_values = handle.borrow().attribute_values.clone();

                Some(#component_ident {
                    handle,
                    attribute_values,
                })
            }

            fn observed_attributes() -> &'static [&'static str] {
                #observed_attributes_const
            }

            fn internal_attributes_update(&self, name: &str, _old_value: &str, new_value: &str) {
                let mut attr = self.attribute_values.borrow_mut();
                attr.set_test_attribute(name, new_value);
            }

            fn set_attribute<T>(&self, name: &str, value: T) -> std::result::Result<(), kaja_web::Error>
            where
                T: ToString,
            {
                <Self as ::kaja_web::ComponentHandle>::set_attribute(self, name, value)
            }

            fn set_attribute_string(&self, name: &str, value: &str) -> std::result::Result<(), kaja_web::Error> {
                <Self as ::kaja_web::ComponentHandle>::set_attribute_string(self, name, value)
            }

            fn is_valid_attribute(&self, name: &str, value: &str) -> bool {
                let attr = self.attribute_values.borrow();

                if attr.validate_test_attribute(name, value).is_err() {
                    ::gloo::console::error!("Failed to parse attribute:", name, "with value:", value, "in set_attribute");
                    return false;
                }

                true
            }

            fn get_attribute_string(&self, name: &str) -> Option<String> {
                <Self as ::kaja_web::ComponentHandle>::get_attribute_string(self, name)
            }

            fn get_attribute<T>(&self, name: &str) -> Option<T>
            where
                T: ::kaja_web::serde::de::DeserializeOwned,
            {
                <Self as ::kaja_web::ComponentHandle>::get_attribute(self, name)
            }

            fn get_attributes(&self) -> std::rc::Rc<std::cell::RefCell<#struct_ident>> {
                <Self as ::kaja_web::ComponentHandle>::get_attributes(self)
            }

            fn borrow(&self) -> std::cell::Ref<'_, #struct_ident> {
                <Self as ::kaja_web::ComponentHandle>::borrow(self)
            }

            fn borrow_mut(&self) -> std::cell::RefMut<'_, #struct_ident> {
                <Self as ::kaja_web::ComponentHandle>::borrow_mut(self)
            }

            fn with_mut<F>(&self, f: F)
            where
                F: FnOnce(&mut #struct_ident),
            {
                <Self as ::kaja_web::ComponentHandle>::with_mut(self, f)
            }

            fn with<F>(&self, f: F)
            where
                F: FnOnce(&#struct_ident),
            {
                <Self as ::kaja_web::ComponentHandle>::with(self, f)
            }

            fn get_id(&self) -> String {
                <Self as ::kaja_web::ComponentHandle>::get_id(self)
            }

            fn try_get_content(&self) -> Option<String> {
                let id = self.get_id();
                let tag = get_element_by_id(&id)?;
                Some(tag.inner_html())
            }

            fn get_content(&self) -> String {
                self.try_get_content().unwrap_or_default()
            }

            #attribute_accessors
        }

        impl ::kaja_web::ComponentHandle for #component_ident {
            type State = #struct_ident;

            fn set_attribute<T>(&self, name: &str, value: T) -> std::result::Result<(), kaja_web::Error>
            where
                T: ToString,
            {
                let value = value.to_string();
                self.set_attribute_string(name, &value)
            }

            fn set_attribute_string(&self, name: &str, value: &str) -> std::result::Result<(), kaja_web::Error> {
                let id = self.get_id();
                let element = get_element_by_id(&id);

                if element.is_none() {
                    ::gloo::console::error!("Element not found for id:", id, "in set_attribute");
                    return Err(Error::Attribute("No elements found".into()));
                }

                if !Self::observed_attributes().contains(&name) {
                    ::gloo::console::error!("Attribute not observed:", name, "in set_attribute");
                    return Err(Error::Attribute("Attribute not observed".into()));
                }

                let valid = self.is_valid_attribute(name, value);

                if !valid {
                    ::gloo::console::error!("Invalid type for attribute value:", value, "for name", name, "in set_attribute");
                    return Err(Error::Attribute("Attribute type invalid".into()));
                }

                let res = element.unwrap().set_attribute(name, value);

                if res.is_err() {
                    ::gloo::console::error!("Failed to set attribute:", name, "in set_attribute");
                    return Err(Error::Attribute("Failed to set attribute.".into()));
                }

                Ok(())
            }

            fn get_attribute_string(&self, name: &str) -> Option<String> {
                let attr = self.attribute_values.borrow();
                attr.get_attribute(name)
            }

            fn get_attribute<T>(&self, name: &str) -> Option<T>
            where
                T: ::kaja_web::serde::de::DeserializeOwned,
            {
                let value = self.get_attribute_string(name)?;

                match #struct_ident::parse_attribute_value::<T>(&value) {
                    Ok(value) => Some(value),
                    Err(_) => {
                        ::gloo::console::error!("Failed to parse attribute:", name, "in", #struct_name_lit);
                        None
                    }
                }
            }

            fn get_attributes(&self) -> std::rc::Rc<std::cell::RefCell<#struct_ident>> {
                self.attribute_values.clone()
            }

            fn borrow(&self) -> std::cell::Ref<'_, #struct_ident> {
                self.attribute_values.borrow()
            }

            fn borrow_mut(&self) -> std::cell::RefMut<'_, #struct_ident> {
                self.attribute_values.borrow_mut()
            }

            fn with_mut<F>(&self, f: F)
            where
                F: FnOnce(&mut #struct_ident),
            {
                let mut attr = self.attribute_values.borrow_mut();
                f(&mut attr);
            }

            fn with<F>(&self, f: F)
            where
                F: FnOnce(&#struct_ident),
            {
                let attr = self.attribute_values.borrow();
                f(&attr);
            }

            fn get_id(&self) -> String {
                self.handle.borrow().id.clone()
            }

            fn get_content(&self) -> String {
                #component_ident::get_content(self)
            }

            fn try_get_content(&self) -> Option<String> {
                #component_ident::try_get_content(self)
            }
        }
    };

    expanded
}
