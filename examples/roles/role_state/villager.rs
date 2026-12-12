pub struct Villager;

#[partial_enum::variant]
impl Villager {
    pub fn won(&self) -> bool {
        true
    }

    pub fn name(&self) -> &'static str {
        "Villager"
    }
}
