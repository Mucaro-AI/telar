use route::geo::{haversine, Point};
use route::route::Route;
use route::units::Distance;

#[test]
fn distance_units() {
    let d = Distance::miles(1.0);
    assert!((d.as_km() - 1.609344).abs() < 1e-9);
    assert!((Distance::km(1.609344).as_miles() - 1.0).abs() < 1e-9);
    assert_eq!(format!("{}", Distance::km(12.34)), "12.3 km");
    assert_eq!(Distance::km(1.0) + Distance::km(2.0), Distance::km(3.0));
    let total: Distance = vec![Distance::km(1.0), Distance::km(0.5)].into_iter().sum();
    assert_eq!(total, Distance::km(1.5));
    assert!(Distance::km(2.0) > Distance::miles(1.0));
}

#[test]
fn routes_use_distance() {
    let paris = Point::new(48.8566, 2.3522);
    let london = Point::new(51.5074, -0.1278);
    let d: Distance = haversine(paris, london);
    assert!((d.as_km() - 343.5).abs() < 1.0);
    let r = Route::new().stop("Paris", paris).stop("London", london).stop("Edinburgh", Point::new(55.9533, -3.1883));
    let t: Distance = r.total();
    assert!(t.as_km() > 850.0 && t.as_km() < 900.0);
    let legs: Distance = r.legs().iter().map(|l| l.distance()).sum();
    assert!((legs.as_km() - t.as_km()).abs() < 1e-9);
    assert_eq!(r.longest_leg().unwrap().to, "Edinburgh");
}
