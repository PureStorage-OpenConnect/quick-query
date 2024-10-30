use std::env;
use std::fs;

use protox::prost::Message;
use protox::prost_reflect::DescriptorPool;
use protox::prost_reflect::DynamicMessage;
use protox::prost_reflect::Value;

#[test]
fn dynamic_message_encodes_uint_fields() {
    // The protocol buffer string
    let proto_string = r#"
        syntax = "proto3";
        package qq;

        message Sample {
            uint32 my_int1 = 1;
            uint64 my_int2 = 2;
            uint32 my_int3 = 3;
            uint32 my_int4 = 4;
            uint32 my_int5 = 5;
            uint64 my_int6 = 6;
        }
    "#;

    let dir = env::temp_dir();
    println!("Temporary directory: {}", dir.display());
    let qq_temp_dir = dir.join("qq_temp_dir");
    fs::create_dir_all(&qq_temp_dir).unwrap();
    let one_proto = qq_temp_dir.join("one.proto");
    fs::write(&one_proto, proto_string).unwrap();

    // https://docs.rs/protox/0.6.0/protox/fn.compile.html
    let file_descriptors = protox::compile(["one.proto"], [qq_temp_dir]).unwrap();

    let pool = DescriptorPool::from_file_descriptor_set(file_descriptors).unwrap();
    let msg_dsc = pool.get_message_by_name("qq.Sample").unwrap();

    // Create a new message instance
    let mut m = DynamicMessage::new(msg_dsc.clone());

    // Set the integer value
    m.try_set_field_by_name("my_int1", Value::U32(11502))
        .unwrap();
    m.try_set_field_by_name("my_int2", Value::U64(24159429149))
        .unwrap();
    m.try_set_field_by_name("my_int3", Value::U32(3)).unwrap();
    m.try_set_field_by_name("my_int4", Value::U32(11502))
        .unwrap();
    m.try_set_field_by_name("my_int5", Value::U32(68)).unwrap();
    m.try_set_field_by_name("my_int6", Value::U64(24159429122))
        .unwrap();

    // Print the encoded bytes
    let enc = m.encode_to_vec();
    println!("Encoded bytes: {:?}", enc);
    println!("Encoded bytes length: {}", enc.len());

    // let new_m = DynamicMessage::decode(msg_dsc.clone(), enc.as_slice()).unwrap();
    // let my_int = new_m.get_field_by_name("my_int").unwrap();
    // assert_eq!(*my_int, Value::I32(76));
}
