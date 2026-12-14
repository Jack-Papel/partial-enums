//! Split an enum across files: each variant is its own struct with its own
//! `impl` block, and the enum (with its methods and their `match` statements)
//! is generated.
//!
//! The enum is written like a trait, and each variant like an implementation
//! of it:
//!
//! ```ignore
//! // role_state.rs
//! mod vigilante;
//! mod villager;
//!
//! #[partial_enum::define]
//! #[derive(Debug)] // derives go after `define`
//! pub trait RoleState {
//!     // Has a body: variants *may* override it. `self` is the whole enum.
//!     pub fn do_ability(&mut self, target: usize) {
//!         self.default_action(target)
//!     }
//!     // No body: every variant *must* implement it.
//!     pub fn won(&self) -> bool;
//! }
//!
//! // role_state/vigilante.rs
//! #[derive(Debug)]
//! pub struct Vigilante { bullets: u8, shot_evil_player: bool }
//!
//! #[partial_enum::variant]
//! impl Vigilante {
//!     pub fn do_ability(&mut self, target: usize) { self.shoot(target) }
//!     pub fn won(&self) -> bool { self.shot_evil_player }
//! }
//!
//! impl Vigilante {
//!     fn shoot(&mut self, target: usize) { /* helpers go in a plain impl */ }
//! }
//! ```
//!
//! `RoleState` becomes `enum RoleState { Vigilante(crate::role_state::vigilante::Vigilante), .. }`,
//! with `From` impls, and an inherent impl holding the methods.
//!
//! # The definition
//!
//! `#[partial_enum::define]` goes on a trait, which becomes an enum of the
//! same name, visibility and attributes. Its body becomes the enum's inherent
//! impl:
//!
//! * A method taking `self` **with** a body: variants that define it are
//!   called; the rest run the body here (where `self` is the whole enum).
//! * A method taking `self` **without** a body (`fn won(&self) -> bool;`):
//!   every variant must define it.
//! * Associated functions without `self`, and consts, pass through.
//!
//! Methods keep the visibility written on them, as in an impl block, so
//! write `pub fn` for the enum's public API. The trait can't be generic or
//! have supertraits.
//!
//! # Variants
//!
//! Every impl block tagged `#[partial_enum::variant]` anywhere in the crate
//! becomes a variant named after its struct, in the crate's module order (the
//! order of `mod` lines, depth first). `#[cfg]`s on the `mod` lines leading
//! to it, and on the impl block, apply to the variant too.
//!
//! A bare `#[partial_enum::variant]` belongs to the enum defined in the
//! nearest enclosing module, or to the crate's only `define` enum. If that's
//! ambiguous, name the enum: `#[partial_enum::variant(RoleState)]`. A struct
//! can be a variant of several enums, with one named block per enum.
//!
//! A variant block holds only the enum's methods (and its kind enums'
//! methods, see [`macro@kind`]): helpers go in a separate, plain impl block.
//!
//! Variant structs can't be generic, and must be visible from the enum's
//! module.
//!
//! # How variants are found
//!
//! The macro reads the crate's source, starting at the crate root that rustc
//! was given and following `mod` declarations (including `#[path]` and inline
//! modules; not modules made by other macros, like `cfg_if!`). Modules whose
//! file is missing or doesn't parse, behind a `#[cfg]`, are skipped.
//!
//! rust-analyzer doesn't tell proc macros their crate root or file, so there
//! the root is guessed from the package layout and `Cargo.toml`, and the enum
//! is found by name. If two enums in the crate share the name, rust-analyzer
//! shows an error asking for a rename.
//!
//! # How it works
//!
//! A proc macro only sees the item it is attached to, so the attributes talk
//! to each other through generated `macro_rules!` macros:
//!
//! * `#[variant]` on `impl Vigilante` emits `__partial_enum_variant_Vigilante!`,
//!   which knows the names (and source locations) of the methods there.
//! * `#[define]` reads the crate to learn the variants, emits the enum, and
//!   calls each variant's macro in turn; the last one hands everything to
//!   `__collect`, which writes the impl block. `#[define]` also emits
//!   `__partial_enum_enum_RoleState!`, which knows the variant list, for
//!   `#[kind]`.
//!
//! Each method becomes a `match self` whose arms forward to
//! `inner.method(args)` for every variant that defines a method of that name.
//! Signatures are checked by the compiler through those calls, and mismatches
//! are reported in the variant's file.
//!
//! Depend on this crate under its default name, `partial_enum`: the generated
//! code refers to `::partial_enum`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::discouraged::Speculative;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Block, Error, FnArg, Ident, ImplItem, ItemImpl, Pat, PatIdent, Path, PathArguments,
    Signature, Token, Type, Visibility, braced, bracketed, parenthesized, parse_macro_input,
    parse_quote, token,
};

fn enum_macro_ident(name: &Ident) -> Ident {
    format_ident!("__partial_enum_enum_{}", name.unraw(), span = name.span())
}

/// The name of a variant block's macro. Blocks tagged with an enum's name
/// get it in theirs, so one struct can be a variant of several enums.
fn variant_macro_name(struct_name: &str, tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("__partial_enum_variant_{struct_name}_{tag}"),
        None => format!("__partial_enum_variant_{struct_name}"),
    }
}

/// The last path segment's identifier of a plain type path like `a::b::Foo<T>`.
fn type_name(ty: &Type) -> syn::Result<&Ident> {
    match ty {
        Type::Path(tp) if tp.qself.is_none() => Ok(&tp.path.segments.last().unwrap().ident),
        _ => Err(Error::new_spanned(ty, "expected a path to a struct, like `Vigilante`")),
    }
}

/// Emits a `macro_rules!` that appends `payload` to whatever state it's given
/// and passes it on to the callback macro, plus a `use` so it can be reached
/// by path from other modules.
fn relay_macro(name: &Ident, payload: TokenStream2) -> TokenStream2 {
    quote! {
        #[doc(hidden)]
        #[allow(unused_macros)]
        macro_rules! #name {
            ([$($callback:tt)*] $($state:tt)*) => {
                $($callback)*! { $($state)* #payload }
            };
        }
        #[doc(hidden)]
        #[allow(unused_imports)]
        pub(crate) use #name;
    }
}

fn no_args(attr: TokenStream, name: &str) -> Option<TokenStream> {
    if attr.is_empty() {
        return None;
    }
    let attr = TokenStream2::from(attr);
    Some(
        Error::new_spanned(attr, format!("`#[partial_enum::{name}]` takes no arguments"))
            .to_compile_error()
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Parsing a definition: `trait Name { items }` (or, for a kind, `enum Name {}`)
// ---------------------------------------------------------------------------

/// The item under `#[define]` or `#[kind]`: a trait whose items may have
/// visibilities, which `syn::ItemTrait` doesn't model.
struct Definition {
    attrs: Vec<Attribute>,
    vis: Visibility,
    /// Written as `enum Name {}`, which only a kind enum may be.
    is_enum: bool,
    name: Ident,
    items: Vec<DispatchItem>,
}

impl Parse for Definition {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis = input.parse()?;
        let is_enum = if input.peek(Token![enum]) {
            input.parse::<Token![enum]>()?;
            true
        } else if input.peek(Token![trait]) {
            input.parse::<Token![trait]>()?;
            false
        } else {
            return Err(input.error("expected `trait Name { .. }`"));
        };
        let name: Ident = input.parse()?;
        if input.peek(Token![<]) {
            return Err(input.error(format!("`{name}` can't be generic")));
        }
        if input.peek(Token![:]) {
            return Err(input.error(format!("`{name}` can't have supertraits: it becomes an enum")));
        }
        if input.peek(Token![where]) {
            return Err(input.error(format!("`{name}` can't have a where clause")));
        }
        let content;
        let brace = braced!(content in input);
        let inner_attrs = content.call(Attribute::parse_inner)?;
        if let Some(attr) = inner_attrs.first() {
            return Err(Error::new_spanned(attr, "inner attributes aren't supported here"));
        }
        let mut items = Vec::new();
        while !content.is_empty() {
            items.push(content.parse()?);
        }
        if is_enum && !items.is_empty() {
            return Err(Error::new(
                brace.span.join(),
                "write a kind enum with methods as a trait: `trait Name { .. }`",
            ));
        }
        Ok(Self { attrs, vis, is_enum, name, items })
    }
}

#[allow(clippy::large_enum_variant)] // short-lived, one per item
enum DispatchItem {
    Fn(DispatchFn),
    Other(ImplItem),
}

struct DispatchFn {
    attrs: Vec<Attribute>,
    vis: Visibility,
    sig: Signature,
    body: Option<Block>,
}

impl DispatchItem {
    /// The name of a method taking `self`, which is what gets dispatched.
    fn dispatched_name(&self) -> Option<&Ident> {
        match self {
            Self::Fn(f) if f.sig.receiver().is_some() => Some(&f.sig.ident),
            _ => None,
        }
    }
}

impl Parse for DispatchItem {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let fork = input.fork();
        let attrs = fork.call(Attribute::parse_outer)?;
        let vis: Visibility = fork.parse()?;
        if let Ok(sig) = fork.parse::<Signature>()
            && (fork.peek(Token![;]) || fork.peek(token::Brace))
        {
            input.advance_to(&fork);
            let body = if input.peek(Token![;]) {
                input.parse::<Token![;]>()?;
                None
            } else {
                Some(input.parse()?)
            };
            return Ok(Self::Fn(DispatchFn { attrs, vis, sig, body }));
        }
        Ok(Self::Other(input.parse()?))
    }
}

// ---------------------------------------------------------------------------
// #[define]
// ---------------------------------------------------------------------------

/// Defines an enum whose variants are split across the crate, written as a
/// trait whose methods the variants implement. See the crate docs.
///
/// ```ignore
/// #[partial_enum::define]
/// #[derive(Debug)]
/// pub trait RoleState {
///     pub fn won(&self) -> bool;
/// }
/// ```
///
/// Generates the enum, `From<Struct>` for each variant's struct, and an
/// inherent impl with the methods.
#[proc_macro_attribute]
pub fn define(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(err) = no_args(attr, "define") {
        return err;
    }
    let tokens = TokenStream2::from(item.clone());
    let def = parse_macro_input!(item as Definition);
    if def.is_enum {
        return Error::new_spanned(
            &def.name,
            "`#[partial_enum::define]` goes on a trait: `pub trait Name { methods }`. \
             Its variants are found in the crate, so there's no list to write",
        )
        .into_compile_error()
        .into();
    }
    expand_define(def, tokens).into()
}

/// One variant, as `#[define]` found it.
struct Entry {
    /// Only `#[cfg]`s: they have to follow the variant into its match arms
    /// and `From` impl.
    cfgs: Vec<Attribute>,
    ident: Ident,
    ty: Type,
    /// The variant block's macro, which knows its methods.
    relay: Path,
}

fn expand_define(def: Definition, tokens: TokenStream2) -> TokenStream2 {
    let discover::Found { entries, kind_methods, error } = discover::variants(&def.name);
    let error = error.map(Error::into_compile_error);
    let Definition { attrs, vis, name, .. } = &def;

    let definitions = entries.iter().map(|Entry { cfgs, ident, ty, .. }| quote!(#(#cfgs)* #ident(#ty)));
    let froms = entries.iter().map(|Entry { cfgs, ident, ty, .. }| {
        quote! {
            #(#cfgs)*
            impl ::core::convert::From<#ty> for #name {
                fn from(inner: #ty) -> Self {
                    Self::#ident(inner)
                }
            }
        }
    });
    let list: Vec<_> = entries
        .iter()
        .map(|Entry { cfgs, ident, ty, relay }| quote!(#(#cfgs)* #ident = #ty => #relay))
        .collect();
    let relay = relay_macro(&enum_macro_ident(name), quote!([#(#list),*]));

    quote! {
        #(#attrs)*
        #vis enum #name {
            #(#definitions),*
        }
        #(#froms)*
        #relay
        ::partial_enum::__collect! { { define { #tokens } [#(#kind_methods),*] } [#(#list),*] }
        #error
    }
}

// ---------------------------------------------------------------------------
// #[variant]
// ---------------------------------------------------------------------------

/// Marks an impl block as a struct's implementation of an enum's methods,
/// which makes the struct a variant of that enum.
///
/// The block holds only methods declared in the enum's definition (or its
/// kind enums'); it may be empty if the variant relies on default bodies.
/// Put helpers in a separate, plain impl block.
///
/// `#[variant(RoleState)]` names the enum, for when it isn't the only one
/// defined in the crate or in an enclosing module.
#[proc_macro_attribute]
pub fn variant(attr: TokenStream, item: TokenStream) -> TokenStream {
    let tag = if attr.is_empty() {
        None
    } else {
        match syn::parse::<Ident>(attr) {
            Ok(tag) => Some(tag),
            Err(e) => {
                return Error::new(e.span(), "expected the name of an enum, like `#[variant(RoleState)]`")
                    .into_compile_error()
                    .into();
            }
        }
    };
    let item = parse_macro_input!(item as ItemImpl);
    expand_variant(item, tag).unwrap_or_else(Error::into_compile_error).into()
}

fn expand_variant(item: ItemImpl, tag: Option<Ident>) -> syn::Result<TokenStream2> {
    if let Some((_, trait_path, _)) = &item.trait_ {
        return Err(Error::new_spanned(
            trait_path,
            "`#[partial_enum::variant]` goes on an inherent impl (`impl Vigilante { .. }`), not a trait impl",
        ));
    }
    let name = type_name(&item.self_ty)?;
    let generic_type = matches!(&*item.self_ty, Type::Path(tp)
        if !matches!(tp.path.segments.last().unwrap().arguments, PathArguments::None));
    if !item.generics.params.is_empty() || generic_type {
        return Err(Error::new_spanned(&item.self_ty, "a variant's struct can't be generic"));
    }

    let mut errors = Vec::new();
    let mut methods = Vec::new();
    for i in &item.items {
        match i {
            ImplItem::Fn(f) => methods.push(f.sig.ident.clone()),
            other => errors.push(Error::new_spanned(
                other,
                "a `#[partial_enum::variant]` block holds only the enum's methods; \
                 put this in a plain `impl` block",
            )),
        }
    }
    let errors = errors.into_iter().map(Error::into_compile_error);
    let macro_name = variant_macro_name(
        &name.unraw().to_string(),
        tag.as_ref().map(|t| t.unraw().to_string()).as_deref(),
    );
    let relay = relay_macro(&Ident::new(&macro_name, name.span()), quote!([#(#methods),*]));
    Ok(quote! {
        #item
        #relay
        #(#errors)*
    })
}

// ---------------------------------------------------------------------------
// #[kind]
// ---------------------------------------------------------------------------

/// Makes the *kind* of a `#[define]` enum: an enum with one fieldless
/// variant per variant there, in the same order and with the same `#[cfg]`s.
///
/// ```ignore
/// #[partial_enum::kind(RoleState)]
/// #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
/// pub enum Role {}
/// ```
///
/// Generates:
/// * `Role::ALL`, every variant in order;
/// * `From<&RoleState>` and `From<RoleState>` for `Role`;
/// * `From<&Jailor>` for `Role`, for each variant's struct.
///
/// Written as a trait instead, its methods dispatch like a `#[define]`'s,
/// except that `role.method(args)` calls the struct's associated function,
/// `Jailor::method(args)`, which is where per-variant constants and
/// constructors go:
///
/// ```ignore
/// #[partial_enum::kind(RoleState)]
/// #[derive(Clone, Copy)]
/// pub trait Role {
///     pub fn max_count(self) -> Option<u8> { None }
/// }
/// ```
///
/// The kind enum goes in the same module as the enum, or names it by path.
#[proc_macro_attribute]
pub fn kind(attr: TokenStream, item: TokenStream) -> TokenStream {
    let target = parse_macro_input!(attr as Path);
    let tokens = TokenStream2::from(item.clone());
    // Parsed now so that mistakes are reported before the macro chain.
    let _ = parse_macro_input!(item as Definition);
    let relay = match helper_macro_path(&target) {
        Ok(path) => path,
        Err(e) => return e.into_compile_error().into(),
    };
    quote!(#relay! { [::partial_enum::__collect] { kind (#target) { #tokens } } }).into()
}

/// `a::b::Foo` becomes `a::b::__partial_enum_enum_Foo`, and `Foo` becomes
/// `self::__partial_enum_enum_Foo`.
fn helper_macro_path(target: &Path) -> syn::Result<Path> {
    let mut path = target.clone();
    let last = path.segments.last_mut().unwrap();
    if !matches!(last.arguments, PathArguments::None) {
        return Err(Error::new_spanned(target, "expected the path to a `#[partial_enum::define]` enum"));
    }
    last.ident = enum_macro_ident(&last.ident);
    if path.leading_colon.is_none() && path.segments.len() == 1 {
        path = parse_quote!(self::#path);
    }
    Ok(path)
}

// ---------------------------------------------------------------------------
// __collect: the macro chain
// ---------------------------------------------------------------------------

/// `{ payload } [ #[cfg..] Variant = path::Struct => path::to::relay, .. ] [ methods of variant 0 ] [ .. ]`
struct CollectState {
    payload: Payload,
    variants: Vec<VariantRef>,
    method_lists: Vec<Vec<Ident>>,
}

enum Payload {
    /// `define { trait tokens } [ methods of the enum's kinds ]`
    Define { def: TokenStream2, kind_methods: Vec<Ident> },
    /// `kind (target enum path) { trait or enum tokens }`
    Kind { target: Path, def: TokenStream2 },
}

struct VariantRef {
    cfgs: Vec<Attribute>,
    ident: Ident,
    ty: Type,
    relay: Path,
}

impl Parse for CollectState {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let payload;
        braced!(payload in input);
        let mode: Ident = payload.parse()?;
        let payload = if mode == "define" {
            let def;
            braced!(def in payload);
            let kinds;
            bracketed!(kinds in payload);
            let kind_methods = Punctuated::<Ident, Token![,]>::parse_terminated(&kinds)?;
            Payload::Define { def: def.parse()?, kind_methods: kind_methods.into_iter().collect() }
        } else if mode == "kind" {
            let target;
            parenthesized!(target in payload);
            let def;
            braced!(def in payload);
            Payload::Kind { target: target.parse()?, def: def.parse()? }
        } else {
            return Err(Error::new(mode.span(), "expected `define` or `kind`"));
        };

        let list;
        bracketed!(list in input);
        let variants = Punctuated::<_, Token![,]>::parse_terminated_with(&list, |input| {
            let cfgs = input.call(Attribute::parse_outer)?;
            let ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let ty = input.parse()?;
            input.parse::<Token![=>]>()?;
            Ok(VariantRef { cfgs, ident, ty, relay: input.parse()? })
        })?;

        let mut method_lists = Vec::new();
        while !input.is_empty() {
            let content;
            bracketed!(content in input);
            let methods = Punctuated::<Ident, Token![,]>::parse_terminated(&content)?;
            method_lists.push(methods.into_iter().collect());
        }
        Ok(Self { payload, variants: variants.into_iter().collect(), method_lists })
    }
}

/// Implementation detail of `#[define]` and `#[kind]`; not public API.
#[doc(hidden)]
#[proc_macro]
pub fn __collect(input: TokenStream) -> TokenStream {
    let tokens = TokenStream2::from(input.clone());
    let state = parse_macro_input!(input as CollectState);
    collect(tokens, state).unwrap_or_else(Error::into_compile_error).into()
}

fn collect(tokens: TokenStream2, state: CollectState) -> syn::Result<TokenStream2> {
    // Still missing some variants' method lists: ask the next variant's macro.
    if let Some(VariantRef { cfgs, relay, .. }) = state.variants.get(state.method_lists.len()) {
        let ask = quote!(#(#cfgs)* #relay! { [::partial_enum::__collect] #tokens });
        if cfgs.is_empty() {
            return Ok(ask);
        }
        // A variant that's configured out has no macro to ask: skip it.
        let predicates = cfgs
            .iter()
            .map(|cfg| Ok(cfg.meta.require_list()?.tokens.clone()))
            .collect::<syn::Result<Vec<_>>>()?;
        return Ok(quote! {
            #ask
            #[cfg(not(all(#(#predicates),*)))]
            ::partial_enum::__collect! { #tokens [] }
        });
    }

    let variants: Vec<Variant> = state
        .variants
        .into_iter()
        .zip(state.method_lists)
        .map(|(VariantRef { cfgs, ident, ty, .. }, methods)| Variant { cfgs, ident, ty, methods })
        .collect();
    match state.payload {
        Payload::Define { def, kind_methods } => {
            let def: Definition = syn::parse2(def)?;
            Ok(finish_define(def, &variants, &kind_methods))
        }
        Payload::Kind { target, def } => {
            let def: Definition = syn::parse2(def)?;
            Ok(finish_kind(def, &target, &variants))
        }
    }
}

struct Variant {
    cfgs: Vec<Attribute>,
    ident: Ident,
    ty: Type,
    /// Spanned where the variant's block defines them.
    methods: Vec<Ident>,
}

fn finish_define(def: Definition, variants: &[Variant], kind_methods: &[Ident]) -> TokenStream2 {
    let Definition { name, items, .. } = def;

    // A variant block holds only methods the enum (or one of its kinds) has.
    let mut errors = Vec::new();
    let known = |m: &Ident| {
        items.iter().any(|i| i.dispatched_name() == Some(m)) || kind_methods.contains(m)
    };
    for v in variants {
        for m in v.methods.iter().filter(|m| !known(m)) {
            let ty = v.ty.to_token_stream().to_string().replace(' ', "");
            let struct_name = &v.ident;
            errors.push(Error::new(
                m.span(),
                format!(
                    "`{m}` isn't one of `{name}`'s methods, so it can't go in `{ty}`'s \
                     `#[partial_enum::variant]` block.\n\
                     Declare it in `{name}`'s definition, or move it to a plain `impl {struct_name}` block."
                ),
            ));
        }
    }
    let errors = errors.into_iter().map(Error::into_compile_error);
    let imp = generate_impl(&name, items, variants, false);
    quote! {
        #imp
        #(#errors)*
    }
}

fn finish_kind(def: Definition, target: &Path, variants: &[Variant]) -> TokenStream2 {
    let Definition { attrs, vis, name, items, .. } = def;

    let definitions = variants.iter().map(|Variant { cfgs, ident, .. }| quote!(#(#cfgs)* #ident));
    let all = variants.iter().map(|Variant { cfgs, ident, .. }| quote!(#(#cfgs)* Self::#ident));
    let from_value = if variants.is_empty() {
        quote!(match *value {})
    } else {
        let arms = variants
            .iter()
            .map(|Variant { cfgs, ident, .. }| quote!(#(#cfgs)* #target::#ident(_) => Self::#ident,));
        quote!(match value { #(#arms)* })
    };
    let from_structs = variants.iter().map(|Variant { cfgs, ident, ty, .. }| {
        quote! {
            #(#cfgs)*
            impl ::core::convert::From<&#ty> for #name {
                fn from(_: &#ty) -> Self {
                    Self::#ident
                }
            }
        }
    });
    let imp = generate_impl(&name, items, variants, true);

    quote! {
        #(#attrs)*
        #vis enum #name {
            #(#definitions),*
        }

        impl #name {
            /// Every variant, in order.
            #vis const ALL: &'static [Self] = &[#(#all),*];
        }

        impl ::core::convert::From<&#target> for #name {
            fn from(value: &#target) -> Self {
                #from_value
            }
        }

        impl ::core::convert::From<#target> for #name {
            fn from(value: #target) -> Self {
                Self::from(&value)
            }
        }

        #(#from_structs)*
        #imp
    }
}

// ---------------------------------------------------------------------------
// Generating the methods
// ---------------------------------------------------------------------------

fn generate_impl(name: &Ident, items: Vec<DispatchItem>, variants: &[Variant], kind: bool) -> TokenStream2 {
    if items.is_empty() {
        return TokenStream2::new();
    }
    let mut errors = Vec::new();
    let items: Vec<TokenStream2> = items
        .into_iter()
        .map(|item| match item {
            DispatchItem::Other(item) => item.into_token_stream(),
            DispatchItem::Fn(f) => {
                let (tokens, error) = generate_fn(f, variants, kind);
                errors.extend(error);
                tokens
            }
        })
        .collect();
    let errors = errors.into_iter().map(Error::into_compile_error);

    quote! {
        impl #name {
            #(#items)*
        }
        #(#errors)*
    }
}

/// Returns the generated method, plus an error if it couldn't be generated
/// properly (in which case the method still exists, with an `unimplemented!()`
/// body, so the error doesn't cascade into "no method named ..." elsewhere).
fn generate_fn(f: DispatchFn, variants: &[Variant], kind: bool) -> (TokenStream2, Option<Error>) {
    let DispatchFn { mut attrs, vis, mut sig, body } = f;
    let markers = match Markers::take(&mut attrs) {
        Ok(markers) => markers,
        Err(e) => return (quote!(#(#attrs)* #vis #sig { ::core::unimplemented!() }), Some(e)),
    };
    let stub = |sig: &Signature| quote!(#(#attrs)* #vis #sig { ::core::unimplemented!() });

    let Some(receiver) = sig.receiver() else {
        // Associated function: nothing to dispatch on.
        return match body {
            Some(body) => (quote!(#(#attrs)* #vis #sig #body), None),
            None => (
                stub(&sig),
                Some(Error::new_spanned(
                    &sig.ident,
                    "only methods taking `self` are dispatched to variants; this one needs a body",
                )),
            ),
        };
    };
    if receiver.colon_token.is_some() {
        let error = Error::new_spanned(
            receiver,
            "only `self`, `&self` and `&mut self` receivers are supported",
        );
        return (stub(&sig), Some(error));
    }
    let by_ref = receiver.reference.is_some();
    if let Some(Some(binding)) = &markers.per_variant
        && kind
    {
        let error = Error::new_spanned(
            binding,
            "a kind enum's variants hold no value to bind; use `#[per_variant]` and the `Variant` type",
        );
        return (stub(&sig), Some(error));
    }

    // Give every argument a plain name to forward. Patterns (and `mut`) are
    // moved into the default body, which is the only place that binds them.
    let mut forward = Vec::new();
    let mut default_prelude = Vec::new();
    for (i, arg) in sig.inputs.iter_mut().enumerate() {
        let FnArg::Typed(arg) = arg else { continue };
        let name = match &*arg.pat {
            Pat::Ident(PatIdent { by_ref: None, subpat: None, mutability, ident, .. }) => {
                if mutability.is_some() {
                    default_prelude.push(quote!(let mut #ident = #ident;));
                }
                ident.clone()
            }
            pat => {
                let name = format_ident!("__partial_enum_arg{}", i);
                let ty = &arg.ty;
                default_prelude.push(quote!(let #pat: #ty = #name;));
                name
            }
        };
        *arg.pat = parse_quote!(#name);
        forward.push(name);
    }

    let method = &sig.ident;
    let span = method.span();
    let turbofish_args: Vec<_> = sig
        .generics
        .params
        .iter()
        .filter_map(|p| match p {
            syn::GenericParam::Type(t) => Some(&t.ident),
            syn::GenericParam::Const(c) => Some(&c.ident),
            syn::GenericParam::Lifetime(_) => None,
        })
        .collect();
    let turbofish = (!turbofish_args.is_empty()).then(|| quote!(::<#(#turbofish_args),*>));
    let dot_await = sig.asyncness.map(|_| quote!(.await));

    let (implementors, missing): (Vec<&Variant>, Vec<&Variant>) = variants
        .iter()
        .partition(|v| v.methods.iter().any(|m| m == method));
    let arms: Vec<TokenStream2> = implementors
        .iter()
        .map(|v| {
            let Variant { cfgs, ident, ty, .. } = v;
            // Spanned at the variant's own method name, so that a signature
            // mismatch is reported in the variant's file.
            let variant_method = v.methods.iter().find(|m| *m == method).unwrap();
            let span = span.located_at(variant_method.span());
            let (pattern, call) = if kind {
                (
                    quote_spanned!(span=> Self::#ident),
                    quote_spanned!(span=> <#ty>::#variant_method #turbofish (#(#forward),*) #dot_await),
                )
            } else {
                (
                    quote_spanned!(span=> Self::#ident(__partial_enum_inner)),
                    quote_spanned!(span=>
                        __partial_enum_inner.#variant_method #turbofish (#(#forward),*) #dot_await),
                )
            };
            let call = if markers.into {
                quote_spanned!(span=> ::core::convert::Into::into(#call))
            } else {
                call
            };
            quote_spanned!(span=> #(#cfgs)* #pattern => #call,)
        })
        .collect();

    let generated_body = if variants.is_empty() && body.is_none() {
        let scrutinee = if by_ref { quote!(*self) } else { quote!(self) };
        quote!({ match #scrutinee {} })
    } else if missing.is_empty() {
        quote!({ match self { #(#arms)* } })
    } else if let Some(body) = &body
        && let Some(binding) = &markers.per_variant
    {
        // A copy of the default body for each variant that lacks the method,
        // with `Variant` naming that variant's struct.
        let default_stmts = &body.stmts;
        let variant_alias = Ident::new("Variant", method.span());
        let copies = missing.iter().map(|Variant { cfgs, ident, ty, .. }| {
            let pattern = match (kind, binding) {
                (true, _) => quote!(Self::#ident),
                (false, Some(binding)) => quote!(Self::#ident(#binding)),
                (false, None) => quote!(Self::#ident(..)),
            };
            quote! {
                #(#cfgs)*
                #pattern => {
                    #[allow(dead_code)]
                    type #variant_alias = #ty;
                    #(#default_prelude)*
                    #(#default_stmts)*
                }
            }
        });
        quote!({
            match self {
                #(#arms)*
                #(#copies)*
            }
        })
    } else if let Some(body) = &body
        && implementors.is_empty()
    {
        // Nothing to dispatch: just the default body.
        let default_stmts = &body.stmts;
        quote!({
            #(#default_prelude)*
            #(#default_stmts)*
        })
    } else if let Some(body) = &body {
        let default_stmts = &body.stmts;
        quote!({
            match self {
                #(#arms)*
                #[allow(unreachable_patterns)] // when #[cfg] removed the variants that needed it
                _ => {
                    #(#default_prelude)*
                    #(#default_stmts)*
                }
            }
        })
    } else {
        let names: Vec<String> = missing
            .iter()
            .map(|v| format!("`{}` ({})", v.ident, v.ty.to_token_stream().to_string().replace(' ', "")))
            .collect();
        let message = format!(
            "`{method}` has no default body, so every variant must implement it, but {} {} not.\n\
             Add `fn {method}` to {} `#[partial_enum::variant]` impl block, \
             or give `{method}` a default body here.",
            names.join(", "),
            if names.len() == 1 { "does" } else { "do" },
            if names.len() == 1 { "its" } else { "each one's" },
        );
        return (stub(&sig), Some(Error::new_spanned(method, message)));
    };

    (quote!(#(#attrs)* #vis #sig #generated_body), None)
}

/// Inert attributes on a method in a definition, removed from the output.
#[derive(Default)]
struct Markers {
    /// `#[per_variant]` is `Some(None)`; `#[per_variant(state)]` is
    /// `Some(Some(state))`.
    per_variant: Option<Option<Ident>>,
    into: bool,
}

impl Markers {
    fn take(attrs: &mut Vec<Attribute>) -> syn::Result<Self> {
        let mut markers = Self::default();
        let mut error = None;
        attrs.retain(|attr| {
            let segments: Vec<String> =
                attr.path().segments.iter().map(|s| s.ident.to_string()).collect();
            let name = match segments.as_slice() {
                [name] | [_, name] if segments.len() == 1 || segments[0] == "partial_enum" => {
                    name.as_str()
                }
                _ => return true,
            };
            match (name, &attr.meta) {
                ("per_variant", syn::Meta::Path(_)) => markers.per_variant = Some(None),
                ("per_variant", syn::Meta::List(list)) => match list.parse_args::<Ident>() {
                    Ok(binding) => markers.per_variant = Some(Some(binding)),
                    Err(_) => {
                        error = Some(Error::new_spanned(
                            &list.tokens,
                            "expected a name to bind the variant's value to, like `#[per_variant(state)]`",
                        ))
                    }
                },
                ("into", syn::Meta::Path(_)) => markers.into = true,
                ("per_variant" | "into", _) => {
                    error = Some(Error::new_spanned(attr, "unexpected arguments"))
                }
                _ => return true,
            }
            false
        });
        match error {
            Some(error) => Err(error),
            None => Ok(markers),
        }
    }
}

/// On a method with a default body in a definition: instead of one default
/// for every variant that lacks the method, put a copy of the body in each of
/// their match arms, where `Variant` is a type alias for that arm's struct.
/// This is what a trait's default method would let you write with `Self`:
///
/// ```ignore
/// #[partial_enum::per_variant]
/// pub fn default_state(&self) -> RoleState {
///     Variant::default().into()
/// }
/// ```
///
/// `#[per_variant(state)]` also binds the arm's struct value to `state` (not
/// on a kind enum, whose variants hold no value).
#[proc_macro_attribute]
pub fn per_variant(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside_definition("per_variant", item)
}

/// On a method in a definition: convert what each variant's method returns
/// with `Into::into`, e.g. so a variant's `fn new_state() -> Self` can back an
/// enum's `fn new_state(&self) -> RoleState`.
#[proc_macro_attribute]
pub fn into(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside_definition("into", item)
}

/// The marker attributes only mean something inside a definition, which
/// removes them before they'd ever expand.
fn outside_definition(name: &str, item: TokenStream) -> TokenStream {
    let item = TokenStream2::from(item);
    let error = Error::new(
        proc_macro2::Span::call_site(),
        format!(
            "`#[partial_enum::{name}]` only goes on methods in a \
             `#[partial_enum::define]` or `#[partial_enum::kind]` trait"
        ),
    )
    .into_compile_error();
    quote!(#error #item).into()
}

// ---------------------------------------------------------------------------
// Discovery: reading the crate for variants
// ---------------------------------------------------------------------------

mod discover {
    use super::{Definition, Entry, variant_macro_name};
    use proc_macro2::Span;
    use quote::ToTokens;
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;
    use syn::ext::IdentExt;
    use syn::parse::Parser;
    use syn::{Attribute, Error, Ident, Item, Meta};

    pub(crate) struct Found {
        pub entries: Vec<Entry>,
        /// Methods of the enum's kind enums, which variant blocks may hold.
        pub kind_methods: Vec<Ident>,
        pub error: Option<Error>,
    }

    /// Finds the variants of the enum `enum_name`, whose definition is at the
    /// macro's call site.
    ///
    /// Problems with single variants come back alongside the variants that
    /// were fine, so one bad file doesn't make every use of the enum an error.
    pub(crate) fn variants(enum_name: &Ident) -> Found {
        let mut errors = Vec::new();
        let (entries, kind_methods) = find(&enum_name.unraw().to_string(), &mut errors).unwrap_or_else(|e| {
            errors.push(e);
            Default::default()
        });
        let error = errors.into_iter().reduce(|mut all, e| {
            all.combine(e);
            all
        });
        Found { entries, kind_methods, error }
    }

    fn fail(msg: impl Into<String>) -> Error {
        Error::new(Span::call_site(), msg.into())
    }

    fn find(name: &str, errors: &mut Vec<Error>) -> syn::Result<(Vec<Entry>, Vec<Ident>)> {
        let here = own_file();
        let krate = load_crate(name, here.as_deref()).map_err(fail)?;

        let mine: Vec<usize> = (0..krate.defines.len())
            .filter(|&i| krate.defines[i].name == name)
            .filter(|&i| here.as_ref().is_none_or(|h| krate.defines[i].file == *h))
            .collect();
        let me = match mine.as_slice() {
            [me] => *me,
            [] => {
                return Err(fail(format!(
                    "can't find `{name}`'s definition in the crate (starting from {}), so its variants \
                     can't be discovered. Is its module declared with `mod`?{}",
                    show(&krate.root),
                    krate.unparsed_note(),
                )));
            }
            _ => {
                return Err(fail(format!(
                    "several `#[partial_enum::define]` enums in this crate are named `{name}`, \
                     and the compiler didn't say which this is: rename one ({})",
                    mine.iter().map(|&i| show(&krate.defines[i].file)).collect::<Vec<_>>().join(", ")
                )));
            }
        };
        // Problems that belong to no enum in particular are reported by the
        // crate's first one.
        let first = me == 0;
        if first {
            for (file, why) in &krate.unparsed {
                errors.push(fail(format!(
                    "can't parse {} to look for `#[partial_enum::variant]`s: {why}",
                    show(file)
                )));
            }
        }

        let mut entries = Vec::new();
        let mut names: HashMap<String, String> = HashMap::new();
        for v in &krate.variants {
            match krate.resolve(v) {
                Ok(owner) if owner == me => {}
                Ok(_) => continue,
                Err(candidates) => {
                    let report = match candidates.first() {
                        Some(&c) => c == me,
                        None => first,
                    };
                    if report {
                        errors.push(fail(krate.unresolved_message(v, &candidates)));
                    }
                    continue;
                }
            }
            let ty = v.type_path();
            if let Some(other) = names.insert(v.struct_name.clone(), ty.clone()) {
                errors.push(fail(format!(
                    "`{name}` would have two variants named `{}`: `{other}` and `{ty}`. Rename one struct",
                    v.struct_name
                )));
                continue;
            }
            let cfgs = v
                .cfgs
                .iter()
                .map(|cfg| Attribute::parse_outer.parse_str(cfg))
                .collect::<syn::Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect();
            let macro_name = variant_macro_name(&v.struct_name, v.tag.as_deref());
            entries.push(Entry {
                cfgs,
                ident: ident(&v.struct_name)?,
                ty: syn::parse_str(&ty)?,
                relay: syn::parse_str(&v.item_path(&macro_name))?,
            });
        }

        let kind_methods = krate
            .kinds
            .iter()
            .filter(|k| k.target == name)
            .flat_map(|k| &k.methods)
            .map(|m| ident(m))
            .collect::<syn::Result<_>>()?;
        Ok((entries, kind_methods))
    }

    /// A path for messages: relative to the package, if it's inside it.
    fn show(path: &Path) -> String {
        std::env::var("CARGO_MANIFEST_DIR")
            .ok()
            .and_then(|dir| path.strip_prefix(canonical(Path::new(&dir))).ok().map(|p| p.display().to_string()))
            .unwrap_or_else(|| path.display().to_string())
    }

    fn ident(name: &str) -> syn::Result<Ident> {
        syn::parse_str::<Ident>(name).or_else(|_| syn::parse_str::<Ident>(&format!("r#{name}")))
    }

    // -- The crate, as read from its files ---------------------------------

    struct Crate {
        root: PathBuf,
        defines: Vec<DefineSite>,
        kinds: Vec<KindSite>,
        variants: Vec<VariantSite>,
        /// Files that are compiled for sure and mention this crate, but that
        /// `syn` can't parse.
        unparsed: Vec<(PathBuf, String)>,
    }

    struct DefineSite {
        /// Module path from the crate root.
        module: Vec<String>,
        /// Canonical.
        file: PathBuf,
        name: String,
    }

    struct KindSite {
        /// The last segment of `#[kind(path::Target)]`.
        target: String,
        /// The ones taking `self`.
        methods: Vec<String>,
    }

    struct VariantSite {
        module: Vec<String>,
        file: PathBuf,
        struct_name: String,
        /// `Some(enum)` for `#[variant(Enum)]`.
        tag: Option<String>,
        /// Every `#[cfg]` from the crate root down, as source text.
        cfgs: Vec<String>,
    }

    impl VariantSite {
        fn item_path(&self, item: &str) -> String {
            let mut path = vec!["crate".to_string()];
            path.extend(self.module.iter().map(|m| raw(m)));
            path.push(raw(item));
            path.join("::")
        }

        fn type_path(&self) -> String {
            self.item_path(&self.struct_name)
        }
    }

    fn raw(name: &str) -> String {
        if syn::parse_str::<Ident>(name).is_ok() { name.to_string() } else { format!("r#{name}") }
    }

    impl Crate {
        /// Which enum a variant block belongs to: the one named by its tag
        /// (any, if bare) in the nearest enclosing module, or else the only
        /// one by that name in the crate. Errs with the candidates.
        fn resolve(&self, v: &VariantSite) -> Result<usize, Vec<usize>> {
            let candidates: Vec<usize> = (0..self.defines.len())
                .filter(|&i| v.tag.as_ref().is_none_or(|t| self.defines[i].name == *t))
                .collect();
            let enclosing = candidates
                .iter()
                .copied()
                .filter(|&i| v.module.starts_with(&self.defines[i].module));
            let depth = enclosing.clone().map(|i| self.defines[i].module.len()).max();
            let nearest: Vec<usize> = enclosing.filter(|&i| Some(self.defines[i].module.len()) == depth).collect();
            match (nearest.as_slice(), candidates.as_slice()) {
                ([one], _) | ([], [one]) => Ok(*one),
                ([], _) => Err(candidates),
                _ => Err(nearest),
            }
        }

        fn unresolved_message(&self, v: &VariantSite, candidates: &[usize]) -> String {
            let at = format!("`{}`'s `#[partial_enum::variant]` block in {}", v.struct_name, show(&v.file));
            match (&v.tag, candidates) {
                (Some(tag), []) => format!("{at} names `{tag}`, but no `#[partial_enum::define]` enum has that name"),
                (None, []) => format!("{at} has no `#[partial_enum::define]` enum to belong to"),
                (tag, _) => {
                    let names = candidates
                        .iter()
                        .map(|&i| {
                            let d = &self.defines[i];
                            format!("`{}` ({})", d.name, show(&d.file))
                        })
                        .collect::<Vec<_>>()
                        .join(" or ");
                    if tag.is_some() {
                        format!("{at} could belong to {names}: rename one")
                    } else {
                        format!(
                            "{at} could belong to {names}: name the enum, like `#[partial_enum::variant({})]`",
                            self.defines[candidates[0]].name
                        )
                    }
                }
            }
        }

        fn unparsed_note(&self) -> String {
            if self.unparsed.is_empty() {
                return String::new();
            }
            let files = self.unparsed.iter().map(|(f, _)| show(f)).collect::<Vec<_>>();
            format!(" (these files couldn't be parsed: {})", files.join(", "))
        }
    }

    /// Reads the crate that defines `enum_name` (in `here`, if known).
    fn load_crate(enum_name: &str, here: Option<&Path>) -> Result<Crate, String> {
        if let Some(root) = root_from_args() {
            return Ok(Crate::read(root));
        }
        // rust-analyzer: guess the crate root, and take the guess that
        // defines the enum.
        let guesses = guessed_roots()?;
        let mut first = None;
        for root in guesses {
            let krate = Crate::read(root);
            if krate.defines.iter().any(|d| d.name == enum_name && here.is_none_or(|h| d.file == h)) {
                return Ok(krate);
            }
            first.get_or_insert(krate);
        }
        first.ok_or_else(|| "can't find this crate's root file".to_string())
    }

    impl Crate {
        fn read(root: PathBuf) -> Self {
            let mut krate =
                Crate { root: root.clone(), defines: Vec::new(), kinds: Vec::new(), variants: Vec::new(), unparsed: Vec::new() };
            let mut seen = HashSet::new();
            krate.walk_file(&root, true, Vec::new(), Vec::new(), &mut seen);
            krate
        }

        /// `mod_rs`: whether the file's child modules live next to it (a
        /// crate root, `mod.rs`, or a file loaded by `#[path]`), rather than
        /// in a directory named after it.
        fn walk_file(
            &mut self,
            file: &Path,
            mod_rs: bool,
            module: Vec<String>,
            cfgs: Vec<String>,
            seen: &mut HashSet<PathBuf>,
        ) {
            let file = canonical(file);
            if !seen.insert(file.clone()) {
                return;
            }
            let Some(summary) = summarize(&file) else { return };
            match &*summary {
                Ok(items) => {
                    let dir = File { path: &file, mod_rs };
                    self.walk_items(items, &dir, &module, &[], &cfgs, seen);
                }
                // Not compiled for sure, or not ours: nothing to report.
                Err(Unparsed { mentions_us, .. }) if !cfgs.is_empty() || !mentions_us => {}
                Err(Unparsed { why, .. }) => self.unparsed.push((file, why.clone())),
            }
        }

        fn walk_items(
            &mut self,
            items: &[SItem],
            file: &File,
            module: &[String],
            inline: &[String],
            cfgs: &[String],
            seen: &mut HashSet<PathBuf>,
        ) {
            for item in items {
                match item {
                    SItem::Mod { name, cfgs: own, path_attr, inline: content } => {
                        let module = [module, std::slice::from_ref(name)].concat();
                        let cfgs = [cfgs, own].concat();
                        match content {
                            Some(items) => {
                                let inline = [inline, std::slice::from_ref(name)].concat();
                                self.walk_items(items, file, &module, &inline, &cfgs, seen);
                            }
                            None => {
                                if let Some((child, mod_rs)) = file.child(name, path_attr.as_deref(), inline) {
                                    self.walk_file(&child, mod_rs, module, cfgs, seen);
                                }
                            }
                        }
                    }
                    SItem::Define { name } => self.defines.push(DefineSite {
                        module: module.to_vec(),
                        file: file.path.to_path_buf(),
                        name: name.clone(),
                    }),
                    SItem::Kind { target, methods } => {
                        self.kinds.push(KindSite { target: target.clone(), methods: methods.clone() })
                    }
                    SItem::Variant { struct_name, tag, cfgs: own } => self.variants.push(VariantSite {
                        module: module.to_vec(),
                        file: file.path.to_path_buf(),
                        struct_name: struct_name.clone(),
                        tag: tag.clone(),
                        cfgs: [cfgs, own].concat(),
                    }),
                }
            }
        }
    }

    struct File<'a> {
        path: &'a Path,
        mod_rs: bool,
    }

    impl File<'_> {
        /// Where `mod name;` in this file (inside the inline modules
        /// `inline`) is loaded from, and whether that file is mod-rs.
        fn child(&self, name: &str, path_attr: Option<&str>, inline: &[String]) -> Option<(PathBuf, bool)> {
            let dir = self.path.parent()?;
            let mut base = if self.mod_rs { dir.to_path_buf() } else { dir.join(self.path.file_stem()?) };
            base.extend(inline);
            if let Some(path) = path_attr {
                let path = if inline.is_empty() { dir.join(path) } else { base.join(path) };
                return path.is_file().then_some((path, true));
            }
            let flat = base.join(format!("{name}.rs"));
            if flat.is_file() {
                return Some((flat, false));
            }
            let nested = base.join(name).join("mod.rs");
            nested.is_file().then_some((nested, true))
        }
    }

    fn canonical(path: &Path) -> PathBuf {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }

    // -- Reading one file ---------------------------------------------------

    /// What discovery needs from a file, as plain strings: tokens lexed here
    /// mustn't outlive the lexing (see [`summarize`]).
    enum SItem {
        Mod {
            name: String,
            cfgs: Vec<String>,
            path_attr: Option<String>,
            /// For `mod name { .. }`.
            inline: Option<Vec<SItem>>,
        },
        Define {
            name: String,
        },
        Kind {
            target: String,
            methods: Vec<String>,
        },
        Variant {
            struct_name: String,
            tag: Option<String>,
            cfgs: Vec<String>,
        },
    }

    struct Unparsed {
        why: String,
        /// Whether the file mentions `partial_enum` at all.
        mentions_us: bool,
    }

    type Summary = Result<Vec<SItem>, Unparsed>;

    /// Reads and summarizes a file, or takes the summary from the last time
    /// it was read, if the file hasn't changed since. (rust-analyzer keeps
    /// its proc-macro server running, and rustc expands each enum in one
    /// process, so files are read once rather than once per enum.)
    ///
    /// Lexes with proc-macro2's own lexer, not rustc's: rustc's reports
    /// errors straight to the user, and these files needn't be valid Rust
    /// (a `#[cfg]`'d-off module, say). Nothing lexed here may outlive this
    /// function except plain strings: mixing tokens from the two lexers panics.
    fn summarize(path: &Path) -> Option<Arc<Summary>> {
        type Cache = HashMap<PathBuf, (Option<SystemTime>, u64, Arc<Summary>)>;
        static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

        let meta = std::fs::metadata(path).ok()?;
        let stamp = (meta.modified().ok(), meta.len());
        if let Ok(cache) = CACHE.lock()
            && let Some((modified, len, summary)) = cache.as_ref().and_then(|c| c.get(path))
            && (*modified, *len) == stamp
            && modified.is_some()
        {
            return Some(summary.clone());
        }

        let src = std::fs::read_to_string(path).ok()?;
        let summary = {
            let _fallback = FallbackLexer::force();
            match syn::parse_file(&src) {
                Ok(ast) => Ok(summarize_items(&ast.items)),
                Err(e) => Err(Unparsed { why: e.to_string(), mentions_us: src.contains("partial_enum") }),
            }
        };
        let summary = Arc::new(summary);
        if let Ok(mut cache) = CACHE.lock() {
            cache.get_or_insert_default().insert(path.to_path_buf(), (stamp.0, stamp.1, summary.clone()));
        }
        Some(summary)
    }

    fn summarize_items(items: &[Item]) -> Vec<SItem> {
        items.iter().filter_map(summarize_item).collect()
    }

    fn summarize_item(item: &Item) -> Option<SItem> {
        match item {
            Item::Mod(m) => Some(SItem::Mod {
                name: m.ident.unraw().to_string(),
                cfgs: cfg_strings(&m.attrs),
                path_attr: m.attrs.iter().find_map(|a| match &a.meta {
                    Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
                        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
                        _ => None,
                    },
                    _ => None,
                }),
                inline: m.content.as_ref().map(|(_, items)| summarize_items(items)),
            }),
            Item::Trait(t) if t.attrs.iter().any(|a| path_is(a, "define")) => {
                Some(SItem::Define { name: t.ident.unraw().to_string() })
            }
            Item::Trait(_) | Item::Enum(_) => {
                let attrs = match item {
                    Item::Trait(t) => &t.attrs,
                    Item::Enum(e) => &e.attrs,
                    _ => unreachable!(),
                };
                let target = attrs.iter().filter(|a| path_is(a, "kind")).find_map(|a| {
                    let path = a.parse_args::<syn::Path>().ok()?;
                    Some(path.segments.last()?.ident.unraw().to_string())
                })?;
                // Re-parsed as a definition, whose methods may have a visibility.
                let methods = match syn::parse2::<Definition>(item.to_token_stream()) {
                    Ok(def) => def.items.iter().filter_map(|i| i.dispatched_name()).map(|m| m.unraw().to_string()).collect(),
                    Err(_) => Vec::new(),
                };
                Some(SItem::Kind { target, methods })
            }
            Item::Impl(imp) => {
                let tag = variant_tag(&imp.attrs)?;
                // An impl that `#[variant]` rejects (a trait impl, a generic
                // one, ..) reports itself.
                if imp.trait_.is_some() || !imp.generics.params.is_empty() {
                    return None;
                }
                let syn::Type::Path(tp) = &*imp.self_ty else { return None };
                let last = tp.path.segments.last()?;
                if tp.qself.is_some() || !last.arguments.is_none() {
                    return None;
                }
                Some(SItem::Variant {
                    struct_name: last.ident.unraw().to_string(),
                    tag,
                    cfgs: cfg_strings(&imp.attrs),
                })
            }
            _ => None,
        }
    }

    /// Only `#[cfg]` (not `#[cfg_attr]`, which may hold something like a
    /// `#[path]` that means nothing on a match arm).
    fn cfg_strings(attrs: &[Attribute]) -> Vec<String> {
        attrs
            .iter()
            .filter(|a| a.path().is_ident("cfg"))
            .map(|a| a.to_token_stream().to_string())
            .collect()
    }

    fn path_is(attr: &Attribute, name: &str) -> bool {
        let segments: Vec<String> = attr.path().segments.iter().map(|s| s.ident.to_string()).collect();
        segments == ["partial_enum", name] || segments == [name]
    }

    /// `Some(None)` for a bare `#[partial_enum::variant]`, `Some(Some(enum))`
    /// for `#[partial_enum::variant(Enum)]`, `None` if untagged.
    fn variant_tag(attrs: &[Attribute]) -> Option<Option<String>> {
        attrs.iter().find_map(|attr| {
            if !path_is(attr, "variant") {
                return None;
            }
            match &attr.meta {
                Meta::Path(_) => Some(None),
                Meta::List(list) => list.parse_args::<Ident>().ok().map(|i| Some(i.unraw().to_string())),
                Meta::NameValue(_) => None,
            }
        })
    }

    struct FallbackLexer;

    impl FallbackLexer {
        fn force() -> Self {
            proc_macro2::fallback::force();
            Self
        }
    }

    impl Drop for FallbackLexer {
        fn drop(&mut self) {
            proc_macro2::fallback::unforce();
        }
    }

    // -- Finding the crate root and the macro's own file ---------------------

    /// The crate root rustc is compiling: the one `.rs` file on its command
    /// line (the proc macro runs inside rustc, so these are rustc's).
    fn root_from_args() -> Option<PathBuf> {
        let mut args = Vec::new();
        for arg in std::env::args_os().skip(1) {
            let arg = arg.to_string_lossy().into_owned();
            // `@file` holds more arguments, one per line.
            if let Some(file) = arg.strip_prefix('@')
                && let Ok(more) = std::fs::read_to_string(file)
            {
                args.extend(more.lines().map(str::to_string));
                continue;
            }
            args.push(arg);
        }
        let mut roots = args
            .iter()
            .filter(|a| a.ends_with(".rs") && !a.starts_with('-'))
            .map(PathBuf::from)
            .filter(|p| p.is_file());
        let root = roots.next()?;
        roots.next().is_none().then(|| canonical(&root))
    }

    /// Where Cargo would put the root of the crate being compiled, most
    /// likely first.
    fn guessed_roots() -> Result<Vec<PathBuf>, String> {
        let dir = std::env::var("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .map_err(|_| "the compiler gave no crate root or package directory".to_string())?;
        let krate = std::env::var("CARGO_CRATE_NAME").unwrap_or_default();
        let normalize = |s: &str| s.replace('-', "_");

        let mut roots = Vec::new();
        for sub in ["src/bin", "examples", "tests", "benches"] {
            let Ok(entries) = std::fs::read_dir(dir.join(sub)) else { continue };
            for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                if normalize(&stem) != krate {
                    continue;
                }
                if path.is_dir() {
                    roots.push(path.join("main.rs"));
                } else if path.extension().is_some_and(|e| e == "rs") {
                    roots.push(path);
                }
            }
        }
        // `path = "..."` in Cargo.toml, for targets in unusual places.
        if let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) {
            for line in manifest.lines() {
                if let Some((key, value)) = line.split_once('=')
                    && key.trim() == "path"
                    && let Some(path) = value.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"'))
                    && path.ends_with(".rs")
                {
                    roots.push(dir.join(path));
                }
            }
        }
        roots.push(dir.join("src/lib.rs"));
        roots.push(dir.join("src/main.rs"));

        let mut seen = HashSet::new();
        roots.retain(|p| p.is_file() && seen.insert(canonical(p)));
        Ok(roots.iter().map(|p| canonical(p)).collect())
    }

    /// The file holding the macro call, if the compiler says (rust-analyzer
    /// doesn't).
    fn own_file() -> Option<PathBuf> {
        let file = proc_macro::Span::call_site().local_file()?;
        // Relative paths are relative to rustc's working directory, which is
        // usually the workspace root; fall back to the package root.
        if file.is_relative()
            && !file.exists()
            && let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR")
        {
            return Some(canonical(&PathBuf::from(dir).join(file)));
        }
        Some(canonical(&file))
    }
}
