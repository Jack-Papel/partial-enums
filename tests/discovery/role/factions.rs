pub struct Town;

#[partial_enum::variant(Faction)]
impl Town {
    pub fn label(&self) -> &'static str {
        "town"
    }
}
