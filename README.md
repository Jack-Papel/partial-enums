# partial-enums

Split an enum across files. Each variant is its own struct, in its own file,
with its own `impl` block. The enum's methods, and their `match` statements,
are generated.

```rust
// role_state.rs
mod vigilante;
mod villager;

// Empty: the variants are discovered from the files next to this one.
#[partial_enum::partial_enum]
pub enum RoleState {}

#[partial_enum::dispatch]
impl RoleState {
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
    fn shoot(&mut self, target: usize) { /* helpers are fine */ }
}
```

This becomes `enum RoleState { Vigilante(vigilante::Vigilante), Villager(villager::Villager) }`,
with `From` impls, and each method in the `#[dispatch]` impl becomes a `match`
that forwards to the variant's method of the same name, or runs the default.
A variant missing a required method is a compile error naming it, and a
signature mismatch is reported in the variant's file.

## Features

- **Discovered variants**: an empty `#[partial_enum]` enum takes its variants
  from the `#[partial_enum::variant]` impl blocks in the `.rs` files directly in
  its child-module directory, in the order of its `mod` lines. Or list them:
  `enum RoleState { Vigilante(vigilante::Vigilante), .. }`.
- **Kind enums**: `#[partial_enum::kind(RoleState)] enum Role {}` generates a
  fieldless enum with the same variants, `Role::ALL`, and `From` conversions. A
  `#[dispatch] impl Role` forwards to the structs' associated functions, which
  suits per-variant constants and constructors.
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
- Discovery reads the enum's directory when it expands. rust-analyzer doesn't
  tell proc macros their file, so there the macro searches the package for the
  enum instead. rust-analyzer also doesn't know about the files the macro read,
  so after changing a variant's methods, the editor may show the old dispatch
  until the enum's file changes or rust-analyzer restarts. `cargo` builds are
  always current.
