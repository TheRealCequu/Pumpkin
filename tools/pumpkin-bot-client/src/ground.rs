//! Where bots can walk.

use std::collections::{HashSet, VecDeque};

/// The surface of a square piece of land that repeats in both directions.
pub struct Ground {
    size: i32,
    /// Height of the feet of a player who stands in the column, row by row.
    feet: Vec<i16>,
}

impl Ground {
    /// A column nobody can stand on, such as water.
    pub const BLOCKED: i16 = i16::MIN;

    /// `None` when `feet` doesn't have `size * size` columns.
    #[must_use]
    pub fn new(size: i32, feet: Vec<i16>) -> Option<Self> {
        let columns = usize::try_from(size).ok()?.checked_pow(2)?;
        (size > 0 && feet.len() == columns).then_some(Self { size, feet })
    }

    #[must_use]
    pub fn feet(&self, x: i32, z: i32) -> Option<i32> {
        let index = z.rem_euclid(self.size) * self.size + x.rem_euclid(self.size);
        let feet = *self.feet.get(index as usize)?;
        (feet != Self::BLOCKED).then(|| i32::from(feet))
    }

    /// The columns within `radius` that can be reached on foot from the best start near `center`,
    /// jumping up at most one block.
    #[must_use]
    pub fn area_around(&self, center: (i32, i32), radius: i32) -> Area {
        const STARTS: i32 = 4;
        let step = (radius / STARTS).max(1);
        let mut best = HashSet::new();
        for start_z in -STARTS..=STARTS {
            for start_x in -STARTS..=STARTS {
                let start = (center.0 + start_x * step, center.1 + start_z * step);
                if best.contains(&start) {
                    continue;
                }
                let found = self.reachable(start, center, radius);
                if found.len() > best.len() {
                    best = found;
                }
            }
        }
        let mut columns: Vec<_> = best.iter().copied().collect();
        columns.sort_unstable();
        Area {
            columns,
            walkable: best,
        }
    }

    fn reachable(
        &self,
        start: (i32, i32),
        center: (i32, i32),
        radius: i32,
    ) -> HashSet<(i32, i32)> {
        let inside = |(x, z): (i32, i32)| (x - center.0).pow(2) + (z - center.1).pow(2) <= radius.pow(2);
        let mut found = HashSet::new();
        if !inside(start) || self.feet(start.0, start.1).is_none() {
            return found;
        }
        found.insert(start);
        let mut queue = VecDeque::from([start]);
        while let Some((x, z)) = queue.pop_front() {
            for next in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                let step = self.feet(next.0, next.1).zip(self.feet(x, z));
                if inside(next)
                    && step.is_some_and(|(to, from)| (to - from).abs() <= 1)
                    && found.insert(next)
                {
                    queue.push_back(next);
                }
            }
        }
        found
    }
}

/// Connected columns of a [`Ground`].
pub struct Area {
    pub columns: Vec<(i32, i32)>,
    walkable: HashSet<(i32, i32)>,
}

impl Area {
    #[must_use]
    pub fn contains(&self, x: i32, z: i32) -> bool {
        self.walkable.contains(&(x, z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_ends_at_water_and_walls() {
        // Two halves with water between them. The bigger one has a wall and a step.
        let size = 32;
        let mut feet = vec![64; 32 * 32];
        for z in 0..32 {
            feet[z * 32 + 10] = Ground::BLOCKED;
            feet[z * 32 + 20] = 65;
            feet[z * 32 + 28] = 67;
        }
        let ground = Ground::new(size, feet).unwrap();
        let area = ground.area_around((16, 16), 15);
        assert!(area.contains(20, 16) && area.contains(27, 16));
        assert!(!area.contains(9, 16) && !area.contains(10, 16) && !area.contains(28, 16));
        // The land repeats
        assert_eq!(ground.feet(20 + 32 * 5, -3), Some(65));
    }
}
