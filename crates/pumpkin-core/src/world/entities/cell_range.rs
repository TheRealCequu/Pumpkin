use pumpkin_util::math::boundingbox::BoundingBox;

use super::entity_store::SECTION_SHIFT;

pub(super) type Cell = [i32; 3];
pub(super) type Section = (i32, i32);

const CELL_SIZE: f64 = 4.0;
/// A chunk is four cells wide.
const CELLS_TO_SECTION_SHIFT: u32 = SECTION_SHIFT + 2;
// This limits index allocation, not entity size or query coverage.
const MAX_ENTITY_CELLS: u64 = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CellRange {
    pub min: Cell,
    pub max: Cell,
}

impl CellRange {
    pub fn of(area: &BoundingBox) -> Option<Self> {
        let min = [area.min.x, area.min.y, area.min.z];
        let max = [area.max.x, area.max.y, area.max.z];
        if min
            .iter()
            .zip(max)
            .any(|(min, max)| !min.is_finite() || !max.is_finite() || *min > max)
        {
            return None;
        }
        Some(Self {
            min: min.map(|n| (n / CELL_SIZE).floor() as i32),
            max: max.map(|n| (n / CELL_SIZE).floor() as i32),
        })
    }

    /// The cells to list an entity in, or `None` if it is too big for them.
    pub fn of_entity(area: &BoundingBox) -> Option<Self> {
        Self::of(area).filter(|range| range.count() <= MAX_ENTITY_CELLS)
    }

    pub fn count(self) -> u64 {
        self.min
            .into_iter()
            .zip(self.max)
            .fold(1u64, |count, (min, max)| {
                count.saturating_mul((i64::from(max) - i64::from(min) + 1) as u64)
            })
    }

    pub fn cells(self) -> impl Iterator<Item = Cell> {
        (self.min[0]..=self.max[0]).flat_map(move |x| {
            (self.min[1]..=self.max[1])
                .flat_map(move |y| (self.min[2]..=self.max[2]).map(move |z| [x, y, z]))
        })
    }

    pub fn contains(self, cell: Cell) -> bool {
        (0..3).all(|axis| self.min[axis] <= cell[axis] && cell[axis] <= self.max[axis])
    }

    /// The first cell both ranges share, if they overlap.
    pub fn first_shared(self, other: Self) -> Cell {
        std::array::from_fn(|axis| self.min[axis].max(other.min[axis]))
    }

    pub const fn sections(self) -> SectionRange {
        SectionRange {
            min: (
                self.min[0] >> CELLS_TO_SECTION_SHIFT,
                self.min[2] >> CELLS_TO_SECTION_SHIFT,
            ),
            max: (
                self.max[0] >> CELLS_TO_SECTION_SHIFT,
                self.max[2] >> CELLS_TO_SECTION_SHIFT,
            ),
        }
    }

    /// The part of this range inside `section`, one of [`Self::sections`].
    pub fn in_section(self, section: Section) -> Self {
        const LAST_CELL: i32 = (1 << CELLS_TO_SECTION_SHIFT) - 1;
        let first = [
            section.0 << CELLS_TO_SECTION_SHIFT,
            i32::MIN,
            section.1 << CELLS_TO_SECTION_SHIFT,
        ];
        let last = [first[0] + LAST_CELL, i32::MAX, first[2] + LAST_CELL];
        Self {
            min: std::array::from_fn(|axis| self.min[axis].max(first[axis])),
            max: std::array::from_fn(|axis| self.max[axis].min(last[axis])),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SectionRange {
    min: Section,
    max: Section,
}

impl SectionRange {
    pub fn count(self) -> u64 {
        let width = i64::from(self.max.0) - i64::from(self.min.0) + 1;
        let depth = i64::from(self.max.1) - i64::from(self.min.1) + 1;
        width as u64 * depth as u64
    }

    pub fn iter(self) -> impl Iterator<Item = Section> {
        (self.min.0..=self.max.0).flat_map(move |x| (self.min.1..=self.max.1).map(move |z| (x, z)))
    }

    pub const fn contains(self, (x, z): Section) -> bool {
        self.min.0 <= x && x <= self.max.0 && self.min.1 <= z && z <= self.max.1
    }
}
