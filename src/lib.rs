//! Split an enum across files: each variant is its own struct with its own
//! `impl` block, and the enum's methods (with their `match` statements) are
//! generated.
//!
//! ```ignore
//! // role_state.rs (or role_state/mod.rs)
//! mod vigilante;
//! mod villager;
//!
//! // Empty: the variants are discovered (see below).
//! #[partial_enum::partial_enum]
//! pub enum RoleState {}
//!
//! #[partial_enum::dispatch]
//! impl RoleState {
//!     // Has a body: variants *may* override it.
//!     pub fn do_ability(&mut self, target: usize) {
//!         self.default_action(target)
//!     }
//!     // No body: every variant *must* implement it.
//!     pub fn won(&self) -> bool;
//! }
//!
//! // role_state/vigilante.rs
//! pub struct Vigilante { bullets: u8, shot_evil_player: bool }
//!
//! #[partial_enum::variant]
//! impl Vigilante {
//!     pub fn do_ability(&mut self, target: usize) { self.shoot(target) }
//!     pub fn won(&self) -> bool { self.shot_evil_player }
//!     fn shoot(&mut self, target: usize) { /* helpers are fine */ }
//! }
//! ```
//!
//! # Discovered variants
//!
//! An empty `#[partial_enum]` enum gets its variants from the `.rs` files
//! directly in the directory of its child modules: `role_state/` for
//! `role_state.rs` or `role_state/mod.rs` (subdirectories aren't searched).
//! Every impl block tagged `#[partial_enum::variant]` there becomes a variant
//! named after its struct, in the order of the `mod` lines; a `#[cfg]` on a
//! `mod` line applies to its variant too. A tagged file without a `mod` line
//! is an error, which also means adding a variant always edits the enum's file,
//! so Cargo knows to rebuild it.
//!
//! If one module has several discovered enums, tags must name theirs:
//! `#[partial_enum::variant(RoleState)]`.
//!
//! Discovery needs the macro to know its own source file. `rustc` provides
//! it. rust-analyzer doesn't, so there the macro searches the package for the
//! empty `#[partial_enum]` enum of that name (preferring one under a directory
//! named after the crate being built). If the name is ambiguous, rust-analyzer
//! shows an error asking for a rename or for the explicit form:
//!
//! ```ignore
//! #[partial_enum::partial_enum]
//! pub enum RoleState {
//!     Vigilante(vigilante::Vigilante),
//!     Villager(villager::Villager),
//! }
//! ```
//!
//! # How it works
//!
//! A proc macro only sees the item it is attached to, so the three attributes
//! talk to each other through generated `macro_rules!` macros:
//!
//! * `#[variant]` on `impl Vigilante` emits `__partial_enum_variant_Vigilante!`,
//!   which knows the names of the methods in that block.
//! * `#[partial_enum]` on the enum emits `__partial_enum_enum_RoleState!`,
//!   which knows the list of variants (and, if it discovered them by reading
//!   their files, their methods too, so the variants' macros aren't needed).
//! * `#[dispatch]` on `impl RoleState` calls the enum's macro, which calls
//!   each variant's macro in turn, and the last one hands everything to
//!   [`__collect`], which writes the real `impl` block.
//!
//! Each method in the `#[dispatch]` impl becomes a `match self` whose arms
//! forward to `inner.method(args)` for every variant that defines a method of
//! that name. Variants that don't define it fall through to the default body;
//! if there is no default body, that's a compile error naming the variant.
//! Signatures are checked by the compiler through those forwarding calls.
//!
//! # Rules
//!
//! * Each listed enum variant wraps exactly one struct: `Name(path::to::Struct)`.
//! * Each variant struct has exactly one `#[partial_enum::variant]` impl
//!   block (it may be empty). Other, plain impl blocks are fine but invisible.
//! * The `#[dispatch]` impl goes in the same module as the enum, because the
//!   variant paths written in the enum are resolved there.
//! * Depend on this crate under its default name, `partial_enum`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::parse::discouraged::Speculative;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Block, Error, FnArg, Generics, Ident, ImplItem, ItemEnum, ItemImpl, Pat, PatIdent,
    Path, PathArguments, Signature, Token, Type, Visibility, braced, bracketed, parse_macro_input,
    parse_quote, token,
};

fn enum_macro_ident(name: &Ident) -> Ident {
    format_ident!("__partial_enum_enum_{}", name, span = name.span())
}

fn variant_macro_ident(name: &Ident) -> Ident {
    format_ident!("__partial_enum_variant_{}", name, span = name.span())
}

/// The last path segment's identifier of a plain type path like `a::b::Foo<T>`.
fn type_name(ty: &Type) -> syn::Result<&Ident> {
    match ty {
        Type::Path(tp) if tp.qself.is_none() => Ok(&tp.path.segments.last().unwrap().ident),
        _ => Err(Error::new_spanned(ty, "expected a path to a struct, like `vigilante::Vigilante`")),
    }
}

/// `a::b::Foo<T>` becomes `a::b::<make(Foo)>`, and `Foo` becomes `self::<make(Foo)>`.
fn helper_macro_path(ty: &Type, make: fn(&Ident) -> Ident) -> syn::Result<Path> {
    type_name(ty)?;
    let Type::Path(tp) = ty else { unreachable!() };
    let mut path = tp.path.clone();
    let last = path.segments.last_mut().unwrap();
    last.ident = make(&last.ident);
    last.arguments = PathArguments::None;
    if path.leading_colon.is_none() && path.segments.len() == 1 {
        path = parse_quote!(self::#path);
    }
    Ok(path)
}

/// Emits a `macro_rules!` that appends `payload` (bracketed groups) to whatever state it's given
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
        Error::new_spanned(attr, format!("`#[{name}]` takes no arguments"))
            .to_compile_error()
            .into(),
    )
}

// ---------------------------------------------------------------------------
// #[partial_enum]
// ---------------------------------------------------------------------------

/// Marks the enum whose variants are split across files.
///
/// Two ways to say what the variants are:
///
/// * **List them**: `enum RoleState { Vigilante(vigilante::Vigilante), .. }`.
///   Every variant wraps one struct that has a `#[partial_enum::variant]`
///   impl block.
/// * **Leave the enum empty** (`enum RoleState {}`) to have them discovered:
///   see the crate docs.
///
/// Also generates `From<Struct>` for the enum (skipped for any struct that
/// appears in more than one variant).
#[proc_macro_attribute]
pub fn partial_enum(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(err) = no_args(attr, "partial_enum") {
        return err;
    }
    let item = parse_macro_input!(item as ItemEnum);
    expand_enum(item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// One variant, as passed along the macro chain.
struct Entry {
    /// Only `#[cfg]`/`#[cfg_attr]`: they have to follow the variant into its
    /// match arms and `From` impl.
    cfgs: Vec<Attribute>,
    ident: Ident,
    ty: Type,
    /// Known up front when discovered; otherwise asked of the variant's macro.
    methods: Option<Vec<Ident>>,
}

fn cfg_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
        .cloned()
        .collect()
}

fn expand_enum(mut item: ItemEnum) -> syn::Result<TokenStream2> {
    let mut discovery_error = None;
    let entries = if item.variants.is_empty() {
        let (entries, error) = discover::variants(&item.ident);
        discovery_error = error.map(Error::into_compile_error);
        for Entry { cfgs, ident, ty, .. } in &entries {
            item.variants.push(parse_quote!(#(#cfgs)* #ident(#ty)));
        }
        entries
    } else {
        let mut entries = Vec::new();
        for v in &item.variants {
            let ty = match &v.fields {
                syn::Fields::Unnamed(f) if f.unnamed.len() == 1 => &f.unnamed[0].ty,
                _ => {
                    return Err(Error::new_spanned(
                        v,
                        format!(
                            "each variant must wrap exactly one struct, like `{0}(path::to::{0})`",
                            v.ident
                        ),
                    ));
                }
            };
            type_name(ty)?;
            entries.push(Entry {
                cfgs: cfg_attrs(&v.attrs),
                ident: v.ident.clone(),
                ty: ty.clone(),
                methods: None,
            });
        }
        entries
    };

    let name = &item.ident;
    let (impl_generics, ty_generics, where_clause) = item.generics.split_for_impl();
    let type_key = |ty: &Type| ty.to_token_stream().to_string();
    let froms = entries
        .iter()
        .filter(|e| entries.iter().filter(|o| type_key(&o.ty) == type_key(&e.ty)).count() == 1)
        .map(|Entry { cfgs, ident, ty, .. }| {
            quote! {
                #(#cfgs)*
                impl #impl_generics ::core::convert::From<#ty> for #name #ty_generics #where_clause {
                    fn from(inner: #ty) -> Self {
                        Self::#ident(inner)
                    }
                }
            }
        });

    let list = entries.iter().map(|Entry { cfgs, ident, ty, .. }| quote!(#(#cfgs)* #ident = #ty));
    // Discovered variants come with their method lists, so the chain can
    // skip asking each variant's macro.
    let method_lists = entries
        .iter()
        .map(|e| e.methods.as_ref().map(|m| quote!([#(#m),*])))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let relay = relay_macro(&enum_macro_ident(name), quote!([#(#list),*] #(#method_lists)*));

    Ok(quote! {
        #item
        #(#froms)*
        #relay
        #discovery_error
    })
}

// ---------------------------------------------------------------------------
// #[variant]
// ---------------------------------------------------------------------------

/// Marks the impl block holding a variant struct's behavior.
///
/// Any method here whose name matches a method in the enum's `#[dispatch]`
/// impl is what that variant's arm calls. Other methods are ordinary helpers.
/// Use exactly one `#[variant]` impl block per struct; it may be empty if the
/// variant relies only on default bodies.
///
/// `#[variant(RoleState)]` restricts the block to the enum named `RoleState`,
/// for when one module holds two discovered enums.
#[proc_macro_attribute]
pub fn variant(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty()
        && let Err(e) = syn::parse::<Ident>(attr)
    {
        return Error::new(e.span(), "expected the name of an enum, like `#[variant(RoleState)]`")
            .into_compile_error()
            .into();
    }
    let item = parse_macro_input!(item as ItemImpl);
    expand_variant(item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand_variant(item: ItemImpl) -> syn::Result<TokenStream2> {
    let name = variant_struct_name(&item)?;
    let methods = method_names(&item);
    let relay = relay_macro(&variant_macro_ident(name), quote!([#(#methods),*]));
    Ok(quote! {
        #item
        #relay
    })
}

fn variant_struct_name(item: &ItemImpl) -> syn::Result<&Ident> {
    if let Some((_, trait_path, _)) = &item.trait_ {
        return Err(Error::new_spanned(
            trait_path,
            "`#[partial_enum::variant]` goes on an inherent impl (`impl Vigilante { .. }`), not a trait impl",
        ));
    }
    type_name(&item.self_ty)
}

fn method_names(item: &ItemImpl) -> Vec<Ident> {
    item.items
        .iter()
        .filter_map(|i| match i {
            ImplItem::Fn(f) => Some(f.sig.ident.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// #[kind]
// ---------------------------------------------------------------------------

/// Makes an empty enum the *kind* of a `#[partial_enum]` enum: one fieldless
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
/// A `#[partial_enum::dispatch] impl Role` forwards `role.method(args)` to
/// the struct's associated function, `Jailor::method(args)`, which is where
/// per-variant constants and constructors go.
#[proc_macro_attribute]
pub fn kind(attr: TokenStream, item: TokenStream) -> TokenStream {
    let target = parse_macro_input!(attr as Path);
    let item = parse_macro_input!(item as ItemEnum);
    expand_kind(target, item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand_kind(target: Path, item: ItemEnum) -> syn::Result<TokenStream2> {
    if !item.variants.is_empty() {
        return Err(Error::new_spanned(
            &item.variants,
            format!(
                "a kind enum's variants come from `{}`, so leave it empty",
                target.to_token_stream().to_string().replace(' ', "")
            ),
        ));
    }
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(&item.generics, "a kind enum can't be generic"));
    }
    let relay = helper_macro_path(&Type::Path(syn::TypePath { qself: None, path: target.clone() }), enum_macro_ident)?;
    Ok(quote!(#relay! { [::partial_enum::__kind] { #item } (#target) }))
}

/// `{ kind enum } (target enum path) [ variants ] [ method lists ].. `
struct KindState {
    item: ItemEnum,
    target: Path,
    variants: Vec<(Vec<Attribute>, Ident, Type)>,
    method_lists: TokenStream2,
}

impl Parse for KindState {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let item_content;
        braced!(item_content in input);
        let target_content;
        syn::parenthesized!(target_content in input);
        Ok(Self {
            item: item_content.parse()?,
            target: target_content.parse()?,
            variants: parse_variant_list(input)?,
            method_lists: input.parse()?,
        })
    }
}

/// Implementation detail of `#[kind]`; not public API.
#[doc(hidden)]
#[proc_macro]
pub fn __kind(input: TokenStream) -> TokenStream {
    let KindState { item, target, variants, method_lists } = parse_macro_input!(input as KindState);
    let ItemEnum { attrs, vis, enum_token, ident: name, .. } = &item;

    let definitions = variants.iter().map(|(cfgs, ident, _)| quote!(#(#cfgs)* #ident));
    let all = variants.iter().map(|(cfgs, ident, _)| quote!(#(#cfgs)* Self::#ident));
    let from_value = if variants.is_empty() {
        quote!(match *value {})
    } else {
        let arms = variants
            .iter()
            .map(|(cfgs, ident, _)| quote!(#(#cfgs)* #target::#ident(_) => Self::#ident,));
        quote!(match value { #(#arms)* })
    };
    let type_key = |ty: &Type| ty.to_token_stream().to_string();
    let from_structs = variants
        .iter()
        .filter(|(_, _, ty)| variants.iter().filter(|(_, _, t)| type_key(t) == type_key(ty)).count() == 1)
        .map(|(cfgs, ident, ty)| {
            quote! {
                #(#cfgs)*
                impl ::core::convert::From<&#ty> for #name {
                    fn from(_: &#ty) -> Self {
                        Self::#ident
                    }
                }
            }
        });
    let list = variants.iter().map(|(cfgs, ident, ty)| quote!(#(#cfgs)* #ident = #ty));
    let relay = relay_macro(&enum_macro_ident(name), quote!(kind [#(#list),*] #method_lists));

    quote! {
        #(#attrs)*
        #vis #enum_token #name {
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
        #relay
    }
    .into()
}

// ---------------------------------------------------------------------------
// Discovery: `#[partial_enum] enum RoleState {}`
// ---------------------------------------------------------------------------

mod discover {
    use super::{Entry, cfg_attrs, method_names, variant_struct_name};
    use proc_macro2::Span;
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Mutex;
    use std::path::{Path, PathBuf};
    use syn::ext::IdentExt;
    use syn::{Error, Ident, Item, ItemImpl, Meta, parse_quote};

    /// Finds the variants of the enum `enum_name`, whose (empty) definition is
    /// at the macro's call site.
    ///
    /// Looks at the `.rs` files directly inside the directory holding the
    /// enum's child modules (`role/` for `role/mod.rs` or `role.rs`), for impl
    /// blocks tagged `#[partial_enum::variant]`. Each becomes a variant named
    /// after its struct, in the order of the enum file's `mod` declarations.
    ///
    /// Problems with single variants come back alongside the variants that
    /// were fine, so one bad file doesn't make every use of the enum an error.
    pub(crate) fn variants(enum_name: &Ident) -> (Vec<Entry>, Option<Error>) {
        let mut errors = Vec::new();
        let variants = find(enum_name, &mut errors).unwrap_or_else(|e| {
            errors.push(e);
            Vec::new()
        });
        let error = errors.into_iter().reduce(|mut all, e| {
            all.combine(e);
            all
        });
        (variants, error)
    }

    fn find(enum_name: &Ident, errors: &mut Vec<Error>) -> syn::Result<Vec<Entry>> {
        let fail = |msg: String| Error::new(Span::call_site(), msg);

        let enum_file = enum_file(enum_name).map_err(|why| {
            fail(format!(
                "can't find the source file of `{enum_name}`, so its variants can't be discovered: {why}. \
                 Rename the enum, or list its variants: `enum {enum_name} {{ Vigilante(vigilante::Vigilante), .. }}`"
            ))
        })?;
        let enum_src = std::fs::read_to_string(&enum_file)
            .map_err(|e| fail(format!("can't read {}: {e}", enum_file.display())))?;
        let enum_ast = syn::parse_file(&enum_src)
            .map_err(|e| fail(format!("can't parse {}: {e}", enum_file.display())))?;

        // `mod name;` declarations, in order, with their #[cfg]s.
        let declared: Vec<(String, Vec<syn::Attribute>)> = enum_ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Mod(m) if m.content.is_none() => {
                    Some((m.ident.to_string(), cfg_attrs(&m.attrs)))
                }
                _ => None,
            })
            .collect();

        // Other enums here that discover their variants: a bare `#[variant]`
        // would be ambiguous between them.
        let discovered_enums: Vec<String> = enum_ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Enum(e) if e.variants.is_empty() && e.attrs.iter().any(is_partial_enum_attr) => {
                    Some(e.ident.to_string())
                }
                _ => None,
            })
            .collect();

        let dir = child_module_dir(&enum_file);
        let mut found: HashMap<String, Vec<Entry>> = HashMap::new();
        for path in sibling_files(&dir, &enum_file) {
            let module = path.file_stem().unwrap().to_string_lossy().into_owned();
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            // Cheap filter before lexing; most files won't mention it.
            if !src.contains("variant") {
                continue;
            }
            let declaration = declared.iter().find(|(m, _)| *m == module);
            let impls = match scan_file(&src, &enum_name.to_string()) {
                Ok(impls) => impls,
                // Only report it for a module that's compiled for sure; files
                // that aren't, or are `#[cfg]`'d, needn't be valid Rust.
                Err(_) if declaration.is_none_or(|(_, cfgs)| !cfgs.is_empty()) => continue,
                Err(e) => {
                    errors.push(fail(format!(
                        "can't parse {} to look for `#[partial_enum::variant]`: {e}",
                        path.display()
                    )));
                    continue;
                }
            };

            let mut entries = Vec::new();
            for VariantImpl { name, named_enum, generic, methods } in impls {
                if !named_enum && discovered_enums.len() > 1 {
                    // Reported by the first of the enums only.
                    if *enum_name == discovered_enums[0] {
                        errors.push(fail(format!(
                            "`{name}` in {} could be a variant of {}: name the enum, \
                             like `#[partial_enum::variant({enum_name})]`",
                            path.display(),
                            discovered_enums.iter().map(|e| format!("`{e}`")).collect::<Vec<_>>().join(" or "),
                        )));
                    }
                    continue;
                }
                if generic {
                    errors.push(fail(format!(
                        "`{name}` in {} is generic, so its type can't be guessed. \
                         List the variants explicitly: `{name}({module}::{name}<..>)`",
                        path.display()
                    )));
                    continue;
                }
                let module_ident = ident(&module)?;
                let name = ident(&name)?;
                let methods = methods.iter().map(|m| ident(m)).collect::<syn::Result<_>>()?;
                entries.push(Entry {
                    cfgs: Vec::new(),
                    ty: parse_quote!(#module_ident::#name),
                    ident: name,
                    methods: Some(methods),
                });
            }
            if entries.is_empty() {
                continue;
            }
            if declaration.is_none() {
                errors.push(fail(format!(
                    "{} has a `#[partial_enum::variant]`, but isn't a module yet: add `mod {module};` to {}",
                    path.display(),
                    enum_file.display()
                )));
                continue;
            }
            found.insert(module, entries);
        }

        let mut variants = Vec::new();
        for (module, cfgs) in declared {
            for mut entry in found.remove(&module).unwrap_or_default() {
                entry.cfgs = cfgs.clone();
                variants.push(entry);
            }
        }
        if variants.is_empty() && errors.is_empty() {
            return Err(fail(format!(
                "found no variants for `{enum_name}`: no file directly in {} has an impl block \
                 tagged `#[partial_enum::variant]`",
                dir.display()
            )));
        }
        Ok(variants)
    }

    fn ident(name: &str) -> syn::Result<Ident> {
        syn::parse_str::<Ident>(name).or_else(|_| syn::parse_str::<Ident>(&format!("r#{name}")))
    }

    /// A `#[variant]` impl block found in a sibling file, as plain strings.
    struct VariantImpl {
        name: String,
        /// `#[variant(EnumName)]` rather than a bare `#[variant]`.
        named_enum: bool,
        generic: bool,
        methods: Vec<String>,
    }

    /// Finds the impl blocks in `src` tagged as variants of `enum_name`.
    ///
    /// Lexes with proc-macro2's own lexer, not rustc's: rustc's reports
    /// errors straight to the user, and these files needn't be valid Rust
    /// (a `#[cfg]`'d-off module, say). Nothing lexed here may outlive this
    /// function except plain strings: mixing tokens from the two lexers panics.
    fn scan_file(src: &str, enum_name: &str) -> Result<Vec<VariantImpl>, String> {
        let _fallback = FallbackLexer::force();
        let ast = syn::parse_file(src).map_err(|e| e.to_string())?;
        Ok(ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Impl(imp) => Some((imp, variant_tag(imp, enum_name)?)),
                _ => None,
            })
            // An impl `#[variant]` rejects (a trait impl, ..) reports itself.
            .filter_map(|(imp, named_enum)| {
                Some(VariantImpl {
                    name: variant_struct_name(imp).ok()?.to_string(),
                    named_enum,
                    generic: !imp.generics.params.is_empty(),
                    methods: method_names(imp).iter().map(|m| m.unraw().to_string()).collect(),
                })
            })
            .collect())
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

    /// The file holding the macro call, as a path this process can open.
    fn enum_file(enum_name: &Ident) -> Result<PathBuf, String> {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from);
        if let Some(file) = proc_macro::Span::call_site().local_file() {
            // Relative paths are relative to rustc's working directory, which
            // is usually the workspace root; fall back to the package root.
            if file.is_relative()
                && !file.exists()
                && let Ok(dir) = &manifest_dir
            {
                return Ok(dir.join(file));
            }
            return Ok(file);
        }
        // rust-analyzer gives proc macros no source location at all, so look
        // through the package for the enum's (empty) definition instead.
        let dir = manifest_dir.map_err(|_| "the compiler gave no file path or package directory".to_string())?;
        let key = (
            dir.clone(),
            std::env::var("CARGO_CRATE_NAME").unwrap_or_default(),
            enum_name.to_string(),
        );

        // rust-analyzer keeps its proc-macro server running, so remember where
        // each enum was found; that costs one file read per expansion instead
        // of a walk over the package. A hit is checked before it's trusted.
        static FOUND: Mutex<BTreeMap<(PathBuf, String, String), PathBuf>> = Mutex::new(BTreeMap::new());
        let cached = FOUND.lock().ok().and_then(|found| found.get(&key).cloned());
        if let Some(file) = cached
            && std::fs::read_to_string(&file).is_ok_and(|src| defines_discovered_enum(&src, &key.2))
        {
            return Ok(file);
        }
        let file = find_enum_definition(&dir, &key.2)?;
        if let Ok(mut found) = FOUND.lock() {
            found.insert(key, file.clone());
        }
        Ok(file)
    }

    fn find_enum_definition(package_dir: &Path, enum_name: &str) -> Result<PathBuf, String> {
        let mut candidates = Vec::new();
        let mut dirs = vec![package_dir.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if path.is_dir() {
                    if !name.starts_with('.') && name != "target" {
                        dirs.push(path);
                    }
                } else if name.ends_with(".rs")
                    && let Ok(src) = std::fs::read_to_string(&path)
                    && src.contains(enum_name)
                    && src.contains("partial_enum")
                    && defines_discovered_enum(&src, enum_name)
                {
                    candidates.push(path);
                }
            }
        }
        // Several crates in one package (an example and a test, say) may use
        // the same name; prefer the one in a directory named after this crate.
        if candidates.len() > 1
            && let Ok(krate) = std::env::var("CARGO_CRATE_NAME")
        {
            let in_crate_dir: Vec<_> = candidates
                .iter()
                .filter(|p| p.components().any(|c| c.as_os_str().to_string_lossy().replace('-', "_") == krate))
                .cloned()
                .collect();
            if !in_crate_dir.is_empty() {
                candidates = in_crate_dir;
            }
        }
        match candidates.len() {
            1 => Ok(candidates.pop().unwrap()),
            0 => Err("the compiler gave no file path, and no file in the package defines it".into()),
            _ => {
                candidates.sort();
                Err(format!(
                    "the compiler gave no file path, and several files define an enum by that name: {}",
                    candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
                ))
            }
        }
    }

    /// Whether `src` defines `#[partial_enum] enum <enum_name> {}` at top level.
    fn defines_discovered_enum(src: &str, enum_name: &str) -> bool {
        let _fallback = FallbackLexer::force();
        syn::parse_file(src).is_ok_and(|ast| {
            ast.items.iter().any(|item| {
                matches!(item, Item::Enum(e) if e.ident == enum_name
                    && e.variants.is_empty()
                    && e.attrs.iter().any(is_partial_enum_attr))
            })
        })
    }

    /// Where `mod foo;` in this file looks for `foo.rs`.
    fn child_module_dir(file: &Path) -> PathBuf {
        let parent = file.parent().unwrap_or(Path::new("."));
        match file.file_stem().and_then(|s| s.to_str()) {
            Some("mod" | "lib" | "main") => parent.to_path_buf(),
            Some(stem) => parent.join(stem),
            None => parent.to_path_buf(),
        }
    }

    /// `dir/*.rs`, not recursive, sorted, without the enum's own file.
    fn sibling_files(dir: &Path, enum_file: &Path) -> Vec<PathBuf> {
        let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut files: Vec<PathBuf> = read
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "rs"))
            .filter(|p| !matches!(p.file_stem().and_then(|s| s.to_str()), Some("mod" | "lib" | "main")))
            .filter(|p| p != enum_file)
            .collect();
        files.sort();
        files
    }

    fn path_is(attr: &syn::Attribute, name: &str) -> bool {
        let segments: Vec<String> = attr.path().segments.iter().map(|s| s.ident.to_string()).collect();
        segments == ["partial_enum", name] || segments == [name]
    }

    fn is_partial_enum_attr(attr: &syn::Attribute) -> bool {
        path_is(attr, "partial_enum")
    }

    /// Whether `imp` is tagged as a variant of `enum_name`: `Some(false)` for
    /// a bare `#[partial_enum::variant]`, `Some(true)` for
    /// `#[partial_enum::variant(EnumName)]`, `None` if untagged or naming
    /// another enum.
    fn variant_tag(imp: &ItemImpl, enum_name: &str) -> Option<bool> {
        imp.attrs.iter().find_map(|attr| {
            if !path_is(attr, "variant") {
                return None;
            }
            match &attr.meta {
                Meta::Path(_) => Some(false),
                Meta::List(list) => list.parse_args::<Ident>().ok().filter(|i| i == enum_name).map(|_| true),
                Meta::NameValue(_) => None,
            }
        })
    }
}

// ---------------------------------------------------------------------------
// #[dispatch]
// ---------------------------------------------------------------------------

/// Marks the enum's impl block whose methods are dispatched to the variants.
///
/// * A method **with** a body: variants that define it are called; the rest
///   run the body here (where `self` is the whole enum).
/// * A method **without** a body (`fn won(&self) -> bool;`): every variant
///   must define it.
/// * Associated functions without `self`, consts and types pass through.
#[proc_macro_attribute]
pub fn dispatch(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(err) = no_args(attr, "partial_enum::dispatch") {
        return err;
    }
    let tokens = TokenStream2::from(item.clone());
    let parsed = parse_macro_input!(item as DispatchImpl);
    let enum_macro = match helper_macro_path(&parsed.self_ty, enum_macro_ident) {
        Ok(path) => path,
        Err(e) => return e.into_compile_error().into(),
    };
    quote!(#enum_macro! { [::partial_enum::__collect] { #tokens } }).into()
}

/// An inherent impl block where methods may lack a body (`fn f(&self);`),
/// which `syn::ItemImpl` doesn't model.
struct DispatchImpl {
    attrs: Vec<Attribute>,
    unsafety: Option<Token![unsafe]>,
    impl_token: Token![impl],
    generics: Generics,
    self_ty: Type,
    inner_attrs: Vec<Attribute>,
    items: Vec<DispatchItem>,
}

#[allow(clippy::large_enum_variant)] // short-lived, one per impl item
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

impl Parse for DispatchImpl {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let unsafety = input.parse()?;
        let impl_token = input.parse()?;
        let mut generics: Generics = input.parse()?;
        let self_ty = input.parse()?;
        if input.peek(Token![for]) {
            return Err(input.error(
                "`#[partial_enum::dispatch]` goes on an inherent impl (`impl RoleState { .. }`), not a trait impl",
            ));
        }
        generics.where_clause = input.parse()?;
        let content;
        braced!(content in input);
        let inner_attrs = content.call(Attribute::parse_inner)?;
        let mut items = Vec::new();
        while !content.is_empty() {
            items.push(content.parse()?);
        }
        Ok(Self { attrs, unsafety, impl_token, generics, self_ty, inner_attrs, items })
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
// __collect: the end of the macro chain
// ---------------------------------------------------------------------------

/// `{ dispatch impl } [kind] [ #[cfg..] Variant = path::Struct, .. ] [ methods of variant 0 ] [ .. ]`
///
/// `kind` means the impl is for a kind enum (see [`macro@kind`]): its variants
/// hold no data, and dispatch goes to the structs' associated functions.
struct CollectState {
    impl_tokens: TokenStream2,
    kind: bool,
    variants: Vec<(Vec<Attribute>, Ident, Type)>,
    method_lists: Vec<Vec<Ident>>,
}

impl Parse for CollectState {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let impl_content;
        braced!(impl_content in input);
        let impl_tokens = impl_content.parse()?;

        let kind = if input.peek(Ident) {
            let marker: Ident = input.parse()?;
            if marker != "kind" {
                return Err(Error::new(marker.span(), "expected `kind`"));
            }
            true
        } else {
            false
        };

        let variants = parse_variant_list(input)?;

        let mut method_lists = Vec::new();
        while !input.is_empty() {
            let content;
            bracketed!(content in input);
            let methods = Punctuated::<Ident, Token![,]>::parse_terminated(&content)?;
            method_lists.push(methods.into_iter().collect());
        }
        Ok(Self { impl_tokens, kind, variants, method_lists })
    }
}

/// `[ #[cfg..] Variant = path::Struct, .. ]`
fn parse_variant_list(input: ParseStream) -> syn::Result<Vec<(Vec<Attribute>, Ident, Type)>> {
    let content;
    bracketed!(content in input);
    let variants = Punctuated::<_, Token![,]>::parse_terminated_with(&content, |input| {
        let cfgs = input.call(Attribute::parse_outer)?;
        let ident = input.parse()?;
        input.parse::<Token![=]>()?;
        Ok((cfgs, ident, input.parse()?))
    })?;
    Ok(variants.into_iter().collect())
}

/// Implementation detail of `#[dispatch]`; not public API.
#[doc(hidden)]
#[proc_macro]
pub fn __collect(input: TokenStream) -> TokenStream {
    let tokens = TokenStream2::from(input.clone());
    let state = parse_macro_input!(input as CollectState);
    collect(tokens, state)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn collect(tokens: TokenStream2, state: CollectState) -> syn::Result<TokenStream2> {
    // Still missing some variants' method lists: ask the next variant's macro.
    if let Some((_, _, ty)) = state.variants.get(state.method_lists.len()) {
        let next = helper_macro_path(ty, variant_macro_ident)?;
        return Ok(quote!(#next! { [::partial_enum::__collect] #tokens }));
    }

    let variants: Vec<Variant> = state
        .variants
        .into_iter()
        .zip(state.method_lists)
        .map(|((cfgs, ident, ty), methods)| Variant { cfgs, ident, ty, methods })
        .collect();
    let imp: DispatchImpl = syn::parse2(state.impl_tokens)?;
    Ok(generate_impl(imp, &variants, state.kind))
}

struct Variant {
    cfgs: Vec<Attribute>,
    ident: Ident,
    ty: Type,
    methods: Vec<Ident>,
}

fn generate_impl(imp: DispatchImpl, variants: &[Variant], kind: bool) -> TokenStream2 {
    let DispatchImpl { attrs, unsafety, impl_token, generics, self_ty, inner_attrs, items } = imp;
    let (impl_generics, _, where_clause) = generics.split_for_impl();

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
        #(#attrs)*
        #unsafety #impl_token #impl_generics #self_ty #where_clause {
            #(#inner_attrs)*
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

/// Inert attributes on a method in a `#[dispatch]` impl, removed from the output.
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

/// On a method with a default body in a `#[dispatch]` impl: instead of one
/// default for every variant that lacks the method, put a copy of the body in
/// each of their match arms, where `Variant` is a type alias for that arm's
/// struct. This is what a trait's default method would let you write with
/// `Self`:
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
    outside_dispatch("per_variant", item)
}

/// On a method in a `#[dispatch]` impl: convert what each variant's method
/// returns with `Into::into`, e.g. so a variant's `fn new_state() -> Self` can
/// back an enum's `fn new_state(&self) -> RoleState`.
#[proc_macro_attribute]
pub fn into(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside_dispatch("into", item)
}

/// The marker attributes only mean something inside a `#[dispatch]` impl,
/// which removes them before they'd ever expand.
fn outside_dispatch(name: &str, item: TokenStream) -> TokenStream {
    let item = TokenStream2::from(item);
    let error = Error::new(
        proc_macro2::Span::call_site(),
        format!("`#[partial_enum::{name}]` only goes on methods in a `#[partial_enum::dispatch]` impl"),
    )
    .into_compile_error();
    quote!(#error #item).into()
}
