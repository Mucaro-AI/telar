//! Routes: an ordered list of stops.
use crate::geo::{haversine, Point};

#[derive(Debug, Clone)]
pub struct Leg {
    pub from: String,
    pub to: String,
    pub a: Point,
    pub b: Point,
}

impl Leg {
    pub fn distance(&self) -> f64 {
        haversine(self.a, self.b)
    }
}

#[derive(Debug, Default)]
pub struct Route {
    stops: Vec<(String, Point)>,
}

impl Route {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(mut self, name: &str, p: Point) -> Self {
        self.stops.push((name.to_string(), p));
        self
    }

    pub fn legs(&self) -> Vec<Leg> {
        self.stops
            .windows(2)
            .map(|w| Leg { from: w[0].0.clone(), to: w[1].0.clone(), a: w[0].1, b: w[1].1 })
            .collect()
    }

    pub fn total(&self) -> f64 {
        self.legs().iter().map(|l| l.distance()).sum()
    }

    pub fn longest_leg(&self) -> Option<Leg> {
        self.legs().into_iter().max_by(|x, y| x.distance().partial_cmp(&y.distance()).unwrap())
    }

    pub fn summary(&self) -> String {
        self.legs().iter().map(|l| format!("{} -> {}: {:.1} km", l.from, l.to, l.distance())).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trip() -> Route {
        Route::new()
            .stop("Paris", Point::new(48.8566, 2.3522))
            .stop("London", Point::new(51.5074, -0.1278))
            .stop("Edinburgh", Point::new(55.9533, -3.1883))
    }

    #[test]
    fn total_adds_legs() {
        let r = trip();
        let sum: f64 = r.legs().iter().map(|l| l.distance()).sum();
        assert!((r.total() - sum).abs() < 1e-9);
        assert!(r.total() > 850.0 && r.total() < 900.0, "{}", r.total());
    }

    #[test]
    fn longest() {
        assert_eq!(trip().longest_leg().unwrap().to, "Edinburgh");
    }

    #[test]
    fn summary_lines() {
        assert!(trip().summary().starts_with("Paris -> London: 343."));
    }
}
