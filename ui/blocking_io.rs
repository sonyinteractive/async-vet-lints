#![allow(dead_code)]

use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
};

async fn reads_from_a_file(file: &mut File) {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
}

async fn reads_from_a_buffered_file(reader: &mut BufReader<File>) {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
}

fn main() {}
