//! Units. Distances are plain f64 kilometres for now.

/// Kilometres per mile.
pub const KM_PER_MILE: f64 = 1.609344;

pub fn km_to_miles(km: f64) -> f64 {
    km / KM_PER_MILE
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts() {
        assert!((super::km_to_miles(1.609344) - 1.0).abs() < 1e-9);
    }
}
