# partial-enums

Split an enum across files. Each variant is its own struct, in its own file,
with its own `impl` block. The enum, its methods and their `match`
statements are generated.

The enum is written like a trait, and each variant like an implementation of
it:

```rust
// role_state.rs
mod vigilante;
mod villager;

#[partial_enum::define]
pub trait RoleState {
    // Has a body: variants *may* override it. `self` is the whole enum here.
    pub fn do_ability(&mut self, target: usize) {
        self.default_action(target)
    }
    // No body: every variant *must* implement it.
    pub fn won(&self) -> bool;
}
```

```rust
// role_state/vigilante.rs
pub struct Vigilante { bullets: u8, shot_evil_player: bool }

#[partial_enum::variant]
impl Vigilante {
    pub fn do_ability(&mut self, target: usize) { self.shoot(target) }
    pub fn won(&self) -> bool { self.shot_evil_player }
}

// Anything that isn't one of `RoleState`'s methods goes in a plain impl.
impl Vigilante {
    fn shoot(&mut self, target: usize) { /* .. */ }
}
```

This becomes `enum RoleState { Vigilante(crate::role_state::vigilante::Vigilante), Villager(..) }`,
with `From` impls, and each method becomes a `match` that forwards to the
variant's method of the same name, or runs the default. A variant missing a
required method is a compile error naming it, and a signature mismatch or a
stray helper method is reported in the variant's file.

## Features

- **Discovered variants**: every `#[partial_enum::variant]` impl block in the
  crate is a variant, in module order. A bare tag belongs to the enum in the
  nearest enclosing module (or the crate's only one); otherwise name it:
  `#[partial_enum::variant(RoleState)]`. A struct can be a variant of several
  enums.
- **Kind enums**: `#[partial_enum::kind(RoleState)] enum Role {}` generates a
  fieldless enum with the same variants, `Role::ALL`, and `From` conversions.
  Written as a trait (`trait Role { .. }`), its methods forward to the
  structs' associated functions, which suits per-variant constants and
  constructors.
- **`#[partial_enum::per_variant]`** on a default method copies its body into
  each variant that lacks the method, with `Variant` naming that variant's
  struct (`Variant::default()`), like `Self` in a trait's default method.
- **`#[partial_enum::into]`** converts what each variant's method returns with
  `Into::into`.

See the crate docs in [`src/lib.rs`](src/lib.rs) for the details and rules,
and [`examples/roles`](examples/roles) for a complete example
(`cargo run --example roles`).

## Notes

- Depend on it under its default name, `partial_enum`: the generated code
  refers to `::partial_enum`.
- Put `#[derive]`s *after* `#[partial_enum::define]`: before it, the compiler
  sees a derive on a trait and rejects it.
- Methods keep the visibility written on them, so write `pub fn` for the
  enum's public API (allowed here, since the trait becomes an enum).
- Discovery reads the crate's source, from the crate root rustc was given,
  following `mod` declarations. rust-analyzer gives proc macros no crate root
  or file, so there the root is guessed from the package layout. rust-analyzer
  also doesn't know about the files the macro read, so after adding or
  removing a variant, the editor may show the old enum until the enum's file
  changes or rust-analyzer restarts. `cargo` builds are always current.
