use my_shop::Store;

fn main() {
    let store = Store::open("a");
    store.add(1);
}
