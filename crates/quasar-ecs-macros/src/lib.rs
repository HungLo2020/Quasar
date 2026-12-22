//! Derive macros for `quasar-ecs`.
//!
//! These produce the same trait implementations as Bevy's own derives, but
//! the generated code names `quasar_ecs` (or the umbrella `quasar` crate)
//! instead of `bevy_ecs`, so games never need `bevy_ecs` in their
//! `Cargo.toml`. Use them through `quasar_ecs::prelude` or `quasar::prelude`.

use bevy_ecs_macro_logic::component::{DeriveComponent, StorageAttribute, StorageTy};
use bevy_macro_utils::{BevyManifest, derive_label};
use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{DeriveInput, Path, parse_macro_input, parse_quote};

/// Path to the hidden `bevy_ecs` re-export, as seen from the crate that
/// invokes the derive.
fn ecs_path() -> Path {
    BevyManifest::shared(|manifest| {
        if manifest.maybe_get_path("quasar-ecs").is_some() {
            parse_quote!(::quasar_ecs::__bevy)
        } else if manifest.maybe_get_path("quasar").is_some() {
            parse_quote!(::quasar::ecs::__bevy)
        } else {
            // Inside quasar-ecs itself (which declares `extern crate self as
            // quasar_ecs`) or a crate that renamed the dependency.
            parse_quote!(quasar_ecs::__bevy)
        }
    })
}

/// Implements `Component`. Accepts Bevy's `#[component(...)]` and
/// `#[require(...)]` attributes (storage, hooks, immutability, relationships).
#[proc_macro_derive(
    Component,
    attributes(component, require, relationship, relationship_target, entities)
)]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let mut ast = parse_macro_input!(input as DeriveInput);
    let derive = match DeriveComponent::parse(&ast, StorageAttribute::Allowed) {
        Ok(value) => value,
        Err(e) => return e.into_compile_error().into(),
    };
    let path = ecs_path();
    match derive.impl_component(&mut ast, &path, StorageTy::Table) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.into_compile_error().into(),
    }
}

/// Implements `Resource` (a resource is also a component in Bevy 0.20).
#[proc_macro_derive(Resource, attributes(component, require))]
pub fn derive_resource(input: TokenStream) -> TokenStream {
    let mut ast = parse_macro_input!(input as DeriveInput);
    let ecs = ecs_path();
    let mut derive = match DeriveComponent::parse(&ast, StorageAttribute::Disallowed) {
        Ok(value) => value,
        Err(e) => return e.into_compile_error().into(),
    };
    let name = ast.ident.clone();
    let (_, ty_generics, _) = ast.generics.split_for_impl();
    derive.additional_requires.push(quote! {
        let resource_component_id = if let ::core::option::Option::Some(id) = required_components.components_registrator().component_id::<#name #ty_generics>() {
            id
        } else {
            required_components.components_registrator().register_component::<#name #ty_generics>()
        };
        required_components.register_required::<#ecs::resource::IsResource>(move || #ecs::resource::IsResource::new(resource_component_id));
    });
    let component = match derive.impl_component(&mut ast, &ecs, StorageTy::SparseSet) {
        Ok(tokens) => tokens,
        Err(e) => return e.into_compile_error().into(),
    };
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    quote! {
        #component
        impl #impl_generics #ecs::resource::Resource for #name #ty_generics #where_clause {}
    }
    .into()
}

fn send_sync_static(ast: &mut DeriveInput) {
    ast.generics
        .make_where_clause()
        .predicates
        .push(parse_quote! { Self: ::core::marker::Send + ::core::marker::Sync + 'static });
}

/// Implements `Message` (buffered messages read with `MessageReader`).
#[proc_macro_derive(Message)]
pub fn derive_message(input: TokenStream) -> TokenStream {
    let mut ast = parse_macro_input!(input as DeriveInput);
    send_sync_static(&mut ast);
    let ecs = ecs_path();
    let name = &ast.ident;
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    quote! { impl #impl_generics #ecs::message::Message for #name #ty_generics #where_clause {} }
        .into()
}

/// Implements a global `Event` (observed with `On<T>`).
#[proc_macro_derive(Event)]
pub fn derive_event(input: TokenStream) -> TokenStream {
    let mut ast = parse_macro_input!(input as DeriveInput);
    send_sync_static(&mut ast);
    let ecs = ecs_path();
    let name = &ast.ident;
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    quote! {
        impl #impl_generics #ecs::event::Event for #name #ty_generics #where_clause {
            type Trigger<'a> = #ecs::event::GlobalTrigger;
        }
    }
    .into()
}

fn label(input: TokenStream, module: &str, name: &str) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let mut path = ecs_path();
    path.segments.push(format_ident!("{}", module).into());
    path.segments.push(format_ident!("{}", name).into());
    derive_label(input, name, &path)
}

/// Implements `ScheduleLabel`.
#[proc_macro_derive(ScheduleLabel)]
pub fn derive_schedule_label(input: TokenStream) -> TokenStream {
    label(input, "schedule", "ScheduleLabel")
}

/// Implements `SystemSet`.
#[proc_macro_derive(SystemSet)]
pub fn derive_system_set(input: TokenStream) -> TokenStream {
    label(input, "schedule", "SystemSet")
}

/// Implements `States` for an enum whose variants have no fields: the
/// variants in order, each with its name.
#[proc_macro_derive(States)]
pub fn derive_states(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    let plain = match &ast.data {
        syn::Data::Enum(data) if data.variants.iter().all(|v| v.fields.is_empty()) => data,
        _ => {
            return syn::Error::new_spanned(
                &ast.ident,
                "States can only be derived for an enum whose variants have no fields",
            )
            .into_compile_error()
            .into();
        }
    };
    let mut path = ecs_path();
    path.segments.pop();
    path.segments.push(format_ident!("states").into());
    path.segments.push(format_ident!("States").into());
    let name = &ast.ident;
    let variants: Vec<_> = plain.variants.iter().map(|v| &v.ident).collect();
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    quote! {
        impl #impl_generics #path for #name #ty_generics #where_clause {
            fn all() -> ::std::vec::Vec<Self> {
                ::std::vec![#(Self::#variants),*]
            }
            fn name(&self) -> ::std::string::String {
                match self {
                    #(Self::#variants => ::std::string::String::from(stringify!(#variants)),)*
                }
            }
        }
    }
    .into()
}
