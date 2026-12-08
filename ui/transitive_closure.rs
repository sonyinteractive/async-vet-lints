#![allow(dead_code)]

async fn reads_each_path(paths: &[&str]) {
    paths.iter().for_each(|path| {
        let _contents = std::fs::read(path);
    });
}

fn main() {}
