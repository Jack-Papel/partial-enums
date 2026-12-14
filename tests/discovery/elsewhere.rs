//! Variants needn't live under their enum's module: the whole crate is searched.
#[derive(Debug, PartialEq, PartialOrd)]
pub struct Doctor;

// One struct can be a variant of several enums, with a named block for each.
#[partial_enum::variant(Role)]
impl Doctor {
    pub fn name(&self) -> String {
        "doctor".into()
    }
}

#[partial_enum::variant(Faction)]
impl Doctor {
    pub fn label(&self) -> &'static str {
        "medical"
    }
}
