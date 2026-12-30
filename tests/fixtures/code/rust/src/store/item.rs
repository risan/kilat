pub struct Item;

impl Item {
    pub fn new() -> Self {
        let name = String::new();
        square!(name);
        Item
    }
}
