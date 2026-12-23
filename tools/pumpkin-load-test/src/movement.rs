use std::f64::consts::{FRAC_PI_3, TAU};

use clap::ValueEnum;
use pumpkin_util::math::vector3::Vector3;
use rand::{RngExt, SeedableRng, rngs::StdRng};

/// Vanilla walking speed of 4.317 m/s in blocks per tick.
const WALK_SPEED: f64 = 0.21585;
/// A walking bot changes its direction every five seconds on average.
const TURN_CHANCE: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Behaviour {
    Stand,
    /// Straight lines with changes of direction.
    Walk,
    Circle,
}

pub struct Walker {
    behaviour: Behaviour,
    radius: f64,
    center: Vector3<f64>,
    /// Radians, turning like the yaw: 0 is +Z, a quarter turn is -X.
    heading: f64,
    rng: StdRng,
}

impl Walker {
    pub fn new(behaviour: Behaviour, radius: f64, center: Vector3<f64>, seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        Self {
            behaviour,
            radius: radius.max(WALK_SPEED * 2.0),
            center,
            heading: rng.random_range(0.0..TAU),
            rng,
        }
    }

    /// Takes over a position the server set. A correction inside the radius keeps the center.
    pub fn teleported(&mut self, position: Vector3<f64>) {
        if horizontal_distance(self.center, position) > self.radius {
            self.center = position;
        }
        self.center.y = position.y;
    }

    pub const fn yaw(&self) -> f32 {
        self.heading.to_degrees() as f32
    }

    /// The position after one more client tick, `None` when standing still.
    pub fn step(&mut self, position: Vector3<f64>) -> Option<Vector3<f64>> {
        match self.behaviour {
            Behaviour::Stand => return None,
            Behaviour::Walk => {
                if horizontal_distance(self.center, self.ahead(position)) > self.radius {
                    let back = (position.x - self.center.x).atan2(self.center.z - position.z);
                    self.heading = back + self.rng.random_range(-FRAC_PI_3..FRAC_PI_3);
                } else if self.rng.random_bool(TURN_CHANCE) {
                    self.heading = self.rng.random_range(0.0..TAU);
                }
            }
            // A circle through the center reaches twice its own radius.
            Behaviour::Circle => self.heading += WALK_SPEED / (self.radius / 2.0),
        }
        Some(self.ahead(position))
    }

    fn ahead(&self, position: Vector3<f64>) -> Vector3<f64> {
        Vector3::new(
            position.x - self.heading.sin() * WALK_SPEED,
            position.y,
            position.z + self.heading.cos() * WALK_SPEED,
        )
    }
}

fn horizontal_distance(a: Vector3<f64>, b: Vector3<f64>) -> f64 {
    (a.x - b.x).hypot(a.z - b.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_bots_cover_ground_without_leaving_the_radius() {
        const RADIUS: f64 = 20.0;
        let center = Vector3::new(3000.5, 80.0, -6000.5);
        for behaviour in [Behaviour::Walk, Behaviour::Circle] {
            for seed in 0..20 {
                let mut walker = Walker::new(behaviour, RADIUS, center, seed);
                let mut position = center;
                let mut farthest = 0.0f64;
                for _ in 0..2000 {
                    position = walker.step(position).unwrap_or(position);
                    farthest = farthest.max(horizontal_distance(center, position));
                }
                assert!(
                    farthest > RADIUS * 0.75 && farthest < RADIUS + 0.5,
                    "{behaviour:?} {seed}: {farthest}"
                );
            }
        }
    }
}
