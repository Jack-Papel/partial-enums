//! Kind enums, `#[per_variant]` defaults and `#[into]`, with an explicit
//! variant list (so method lists come from the variants' macros).
mod pets {
    #[partial_enum::partial_enum]
    #[derive(Debug, Clone, PartialEq)]
    pub enum Pet {
        Dog(dog::Dog),
        Cat(cat::Cat),
        Fish(fish::Fish),
    }

    #[partial_enum::kind(Pet)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Species {}

    #[partial_enum::dispatch]
    impl Pet {
        pub fn species(&self) -> Species {
            Species::from(self)
        }

        /// Defaults to the struct's own `Debug`, which needs its type.
        #[partial_enum::per_variant(pet)]
        pub fn describe(&self) -> String {
            format!("{pet:?} ({})", std::any::type_name::<Variant>().rsplit("::").next().unwrap())
        }
    }

    #[partial_enum::dispatch]
    impl Species {
        pub fn all_names() -> Vec<&'static str> {
            Self::ALL.iter().map(|s| s.name()).collect()
        }

        pub fn name(self) -> &'static str;

        pub fn legs(&self) -> u8 {
            4
        }

        #[partial_enum::into]
        #[partial_enum::per_variant]
        pub fn adopt(&self) -> Pet {
            Variant::default().into()
        }
    }

    pub mod dog {
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct Dog {
            pub good: bool,
        }

        #[partial_enum::variant]
        impl Dog {
            pub fn name() -> &'static str {
                "dog"
            }
            // Returns `Self`; `#[into]` makes it a `Pet`.
            pub fn adopt() -> Self {
                Dog { good: true }
            }
        }
    }

    pub mod cat {
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct Cat;

        #[partial_enum::variant]
        impl Cat {
            pub fn name() -> &'static str {
                "cat"
            }
            pub fn describe(&self) -> String {
                "a cat".into()
            }
        }
    }

    pub mod fish {
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct Fish {
            pub fins: u8,
        }

        #[partial_enum::variant]
        impl Fish {
            pub fn name() -> &'static str {
                "fish"
            }
            pub fn legs() -> u8 {
                0
            }
        }
    }
}

use pets::{Pet, Species};

#[test]
fn kind_enum_mirrors_the_variants_in_order() {
    assert_eq!(Species::ALL, &[Species::Dog, Species::Cat, Species::Fish]);
    assert!(Species::Dog < Species::Fish);
    assert_eq!(Pet::from(pets::cat::Cat).species(), Species::Cat);
    assert_eq!(Species::from(&pets::fish::Fish::default()), Species::Fish);
    assert_eq!(Species::from(Pet::from(pets::dog::Dog::default())), Species::Dog);
}

#[test]
fn kind_dispatch_calls_associated_functions() {
    assert_eq!(Species::all_names(), ["dog", "cat", "fish"]);
    assert_eq!(Species::Fish.legs(), 0);
    assert_eq!(Species::Cat.legs(), 4);
}

#[test]
fn per_variant_defaults_and_into() {
    assert_eq!(Species::Dog.adopt(), Pet::Dog(pets::dog::Dog { good: true }));
    assert_eq!(Species::Fish.adopt(), Pet::Fish(pets::fish::Fish { fins: 0 }));
    assert_eq!(Pet::from(pets::cat::Cat).describe(), "a cat");
    assert_eq!(Pet::from(pets::fish::Fish { fins: 2 }).describe(), "Fish { fins: 2 } (Fish)");
}
