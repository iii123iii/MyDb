mod slotted;
mod store;

#[cfg(test)]
mod tests;

pub use slotted::PAGE_SIZE;
pub use store::{Page, PageStore};
