pub mod vigilante;
pub mod villager;

// Variants are discovered from the `#[partial_enum::variant]` impl blocks in
// role_state/*.rs, in the order of the `mod` lines above.
#[partial_enum::partial_enum]
pub enum RoleState {}

#[partial_enum::dispatch]
impl RoleState {
    /// Has a body, so variants may override it. `self` here is the whole enum.
    pub fn do_ability(&mut self, target: usize, target_is_evil: bool) {
        self.default_action(target, target_is_evil)
    }

    /// No body, so every variant must implement it.
    pub fn won(&self) -> bool;

    pub fn name(&self) -> &'static str;

    // Not part of the dispatch: no variant defines it, and it has a body.
    fn default_action(&mut self, target: usize, _target_is_evil: bool) {
        println!("{} has no ability to use on player {target}", self.name());
    }
}
