use std::{
    fmt::{self, Debug, Formatter},
    hash::{Hash, Hasher},
    ops::{Deref, DerefMut},
    sync::Arc,
};

/// The stacks or pages inside of an item. Copies of the item share them until one is changed, as
/// a full container can hold megabytes and its item is copied and compared all the time.
#[derive(Clone)]
#[expect(
    clippy::rc_buffer,
    reason = "a bundle that nobody shares adds and removes items in place"
)]
pub struct SharedList<T: 'static>(Option<Arc<Vec<T>>>);

impl<T> SharedList<T> {
    const NOTHING: &'static Vec<T> = &Vec::new();

    #[must_use]
    pub const fn new() -> Self {
        Self(None)
    }

    /// Whether both are the same list in memory. `false` says nothing about the contents.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(own), Some(other)) => Arc::ptr_eq(own, other),
            (None, None) => true,
            _ => false,
        }
    }
}

impl<T: PartialEq> PartialEq for SharedList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || **self == **other
    }
}

impl<T: Eq> Eq for SharedList<T> {}

impl<T: Hash> Hash for SharedList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: Debug> Debug for SharedList<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T> Default for SharedList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> From<Vec<T>> for SharedList<T> {
    fn from(items: Vec<T>) -> Self {
        Self((!items.is_empty()).then(|| Arc::new(items)))
    }
}

impl<T> FromIterator<T> for SharedList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Vec::from_iter(iter).into()
    }
}

impl<T> Deref for SharedList<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        self.0.as_deref().unwrap_or(Self::NOTHING)
    }
}

impl<T: Clone> DerefMut for SharedList<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        Arc::make_mut(self.0.get_or_insert_default())
    }
}

impl<'a, T> IntoIterator for &'a SharedList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut SharedList<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ContainerImpl, WritableBookContentImpl};
    use crate::{item::Item, item_stack::ItemStack};

    #[test]
    fn copies_of_a_shulker_box_share_the_contents_until_one_changes() {
        let mut full = ItemStack::new(1, &Item::SHULKER_BOX);
        full.set_data_component(ContainerImpl {
            items: vec![(0, ItemStack::new(3, &Item::DIAMOND))].into(),
        });
        let mut copy = full.clone();
        let contents = |stack: &ItemStack| {
            let container = stack.get_data_component::<ContainerImpl>();
            container.unwrap().items.clone()
        };
        assert!(contents(&copy).is_same(&contents(&full)));

        let container = copy.get_data_component_mut::<ContainerImpl>().unwrap();
        container.items[0].1.item_count = 1;
        assert_eq!(contents(&full)[0].1.item_count, 3);
        assert!(!copy.are_equal(&full));
    }

    #[test]
    fn copies_of_a_book_share_the_pages() {
        let mut book = ItemStack::new(1, &Item::WRITABLE_BOOK);
        book.set_data_component(WritableBookContentImpl {
            pages: vec!["page".to_string().into()].into(),
        });
        let copy = book.clone();
        let pages = |stack: &ItemStack| {
            let book = stack.get_data_component::<WritableBookContentImpl>();
            book.unwrap().pages.as_ptr()
        };
        assert_eq!(pages(&copy), pages(&book));
    }
}
