mod shapes {
    #[partial_enum::partial_enum]
    #[derive(Debug, Clone, PartialEq)]
    pub enum Shape {
        Circle(circle::Circle),
        Square(square::Square),
        Dot(dot::Dot),
    }

    #[partial_enum::dispatch]
    impl Shape {
        pub const ORIGIN: (f64, f64) = (0.0, 0.0);

        pub fn new_dot() -> Self {
            dot::Dot.into()
        }

        pub fn area(&self) -> f64 {
            0.0
        }

        pub fn name(&self) -> String;

        /// Destructuring pattern and `mut` binding, both used only by the default.
        pub fn scale(&mut self, (num, den): (f64, f64), mut times: u32) {
            while times > 0 {
                let _ = num / den;
                times -= 1;
            }
        }

        /// By-value receiver; the default body still gets to use `self`.
        pub fn into_label(self) -> String {
            format!("unlabelled {}", self.name())
        }

        /// Borrowing return value alongside a default that also uses `self`.
        pub fn radius_mut(&mut self) -> Option<&mut f64> {
            let _ = self.name();
            None
        }

        pub fn describe<T: std::fmt::Display>(&self, extra: T) -> String {
            format!("{} {extra}", self.name())
        }

        pub async fn fetch(&self) -> u32 {
            0
        }
    }

    pub mod circle {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Circle {
            pub r: f64,
        }

        #[partial_enum::variant]
        impl Circle {
            pub fn area(&self) -> f64 {
                std::f64::consts::PI * self.r * self.r
            }
            pub fn name(&self) -> String {
                "circle".into()
            }
            pub fn scale(&mut self, (n, d): (f64, f64), times: u32) {
                for _ in 0..times {
                    self.r *= n / d;
                }
            }
            pub fn into_label(self) -> String {
                format!("circle of radius {}", self.r)
            }
            pub fn radius_mut(&mut self) -> Option<&mut f64> {
                Some(&mut self.r)
            }
            pub fn describe<U: std::fmt::Display>(&self, extra: U) -> String {
                format!("round {extra}")
            }
            pub async fn fetch(&self) -> u32 {
                7
            }
        }
    }

    pub mod square {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Square(pub f64);

        #[partial_enum::variant]
        impl Square {
            pub fn area(&self) -> f64 {
                self.0 * self.0
            }
            pub fn name(&self) -> String {
                "square".into()
            }
        }
    }

    pub mod dot {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Dot;

        #[partial_enum::variant]
        impl Dot {
            pub fn name(&self) -> String {
                "dot".into()
            }
        }
    }
}

use shapes::circle::Circle;
use shapes::square::Square;
use shapes::Shape;

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[test]
fn required_methods_dispatch_to_every_variant() {
    assert_eq!(Shape::from(Circle { r: 1.0 }).name(), "circle");
    assert_eq!(Shape::from(Square(2.0)).name(), "square");
    assert_eq!(Shape::new_dot().name(), "dot");
}

#[test]
fn optional_methods_fall_back_to_the_default() {
    assert_eq!(Shape::from(Square(2.0)).area(), 4.0);
    assert!((Shape::from(Circle { r: 1.0 }).area() - std::f64::consts::PI).abs() < 1e-9);
    assert_eq!(Shape::new_dot().area(), 0.0);
}

#[test]
fn patterns_and_mut_arguments() {
    let mut c = Shape::from(Circle { r: 1.0 });
    c.scale((3.0, 1.0), 2);
    assert_eq!(c, Shape::Circle(Circle { r: 9.0 }));

    let mut s = Shape::from(Square(1.0));
    s.scale((3.0, 1.0), 2);
    assert_eq!(s, Shape::Square(Square(1.0)));
}

#[test]
fn by_value_receiver() {
    assert_eq!(Shape::from(Circle { r: 2.0 }).into_label(), "circle of radius 2");
    assert_eq!(Shape::from(Square(1.0)).into_label(), "unlabelled square");
}

#[test]
fn borrowed_return_values() {
    let mut c = Shape::from(Circle { r: 1.0 });
    *c.radius_mut().unwrap() = 5.0;
    assert_eq!(c, Shape::Circle(Circle { r: 5.0 }));
    assert_eq!(Shape::new_dot().radius_mut(), None);
}

#[test]
fn generic_and_async_methods() {
    assert_eq!(Shape::from(Circle { r: 1.0 }).describe(3), "round 3");
    assert_eq!(Shape::new_dot().describe("x"), "dot x");
    assert_eq!(block_on(Shape::from(Circle { r: 1.0 }).fetch()), 7);
    assert_eq!(block_on(Shape::new_dot().fetch()), 0);
}

#[test]
fn consts_pass_through() {
    assert_eq!(Shape::ORIGIN, (0.0, 0.0));
}
