#[derive(Debug, PartialEq, PartialOrd)]
pub struct Seer;

// Two enums discover variants in role/, so the tag names one.
#[partial_enum::variant(Role)]
impl Seer {
    pub fn name(&self) -> String {
        super::helpers::shout("seer")
    }
}
