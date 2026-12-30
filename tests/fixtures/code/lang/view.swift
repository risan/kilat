struct A: View { @State private var x = 0; var body: some View { Text("Hi \(x + 1) \n").padding() } func go(_ a: Int) -> String? { guard let b = a else { return nil } } }
