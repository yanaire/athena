fn main() {
    let schema = athena_core::desktop::schema();
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
