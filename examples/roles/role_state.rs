pub mod vigilante;
pub mod villager;

// The enum's variants are the `#[partial_enum::variant]` blocks anywhere in
// the crate (here, role_state/*.rs), in module order.
#[partial_enum::define]
pub trait RoleState {
    /// Has a body, so variants may override it. `self` here is the whole enum.
    pub fn do_ability(&mut self, target: usize, target_is_evil: bool) {
        self.default_action(target, target_is_evil)
    }

    /// No body, so every variant must implement it.
    pub fn won(&self) -> bool;

    pub fn name(&self) -> &'static str;

    // No variant defines it, so it's just a method on the enum.
    fn default_action(&mut self, target: usize, _target_is_evil: bool) {
        println!("{} has no ability to use on player {target}", self.name());
    }
}
