//! Generates the messages and the native half of every service in `proto/`, and embeds the Java
//! half of the bridge if it was built.

use std::{
    env,
    fmt::Write,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use prost_build::{Config, Service, ServiceGenerator};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Writes a table with one entry per call of a service. `WorldCalls.GetBiome` ends up in
/// `calls::world::get_biome`.
struct NativeCalls(Arc<Mutex<Vec<String>>>);

impl ServiceGenerator for NativeCalls {
    fn generate(&mut self, service: Service, buf: &mut String) {
        let name = &service.name;
        let area = name.trim_end_matches("Calls").to_lowercase();
        let table = format!("{}_CALLS", area.to_uppercase());
        // Writing into a string never fails.
        let _ = write!(
            buf,
            "pub const {table}: crate::host::ffi::Service = crate::host::ffi::Service {{\n\
             class: \"{}/{name}\",\n\
             names: \"{}\",\n\
             calls: &[\n",
            service.package.replace('.', "/"),
            service
                .methods
                .iter()
                .map(|method| method.proto_name.as_str())
                .collect::<Vec<_>>()
                .join(","),
        );
        for method in &service.methods {
            let _ = write!(
                buf,
                "{{\n\
                 unsafe extern \"C\" fn call(request: *const u8, length: usize, answer_length: *mut isize) -> *const u8 {{\n\
                 // SAFETY: the Java half passes a request and room for the length of the answer.\n\
                 unsafe {{ crate::host::ffi::serve(\"{name}.{}\", request, length, answer_length, crate::calls::{area}::{}) }}\n\
                 }}\n\
                 call\n\
                 }},\n",
                method.proto_name, method.name,
            );
        }
        *buf += "],\n};\n";
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{}::{table}", service.package.replace('.', "::")));
    }
}

fn protos(folder: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            protos(&path, found)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "proto")
        {
            found.push(path);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    println!("cargo::rerun-if-changed=proto");
    let mut files = Vec::new();
    protos(Path::new("proto"), &mut files)?;
    files.sort();

    let services = Arc::default();
    Config::new()
        .protoc_executable(protoc_bin_vendored::protoc_bin_path()?)
        .service_generator(Box::new(NativeCalls(Arc::clone(&services))))
        .include_file("proto.rs")
        .compile_protos(&files, &[PathBuf::from("proto")])?;
    let mut table = "&[\n".to_owned();
    for service in &*services.lock().unwrap_or_else(PoisonError::into_inner) {
        writeln!(table, "&crate::proto::{service},")?;
    }
    table += "]";
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("services.rs"),
        table,
    )?;

    println!("cargo::rustc-check-cfg=cfg(no_java_bridge)");
    println!("cargo::rerun-if-env-changed=PHYNIX_JAVA_BRIDGE");
    let folder = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let named = env::var("PHYNIX_JAVA_BRIDGE").map(PathBuf::from);
    if let Ok(jar) = &named
        && !jar.is_file()
    {
        return Err(format!(
            "PHYNIX_JAVA_BRIDGE names {}, which is no file",
            jar.display()
        )
        .into());
    }
    let jar = named.unwrap_or_else(|_| folder.join("java/patchbukkit/build/libs/patchbukkit.jar"));
    if jar.is_file() {
        println!("cargo::rerun-if-changed={}", jar.display());
        println!("cargo::rustc-env=PHYNIX_JAVA_BRIDGE={}", jar.display());
    } else {
        // Cargo would run this again on every build because of a file that does not exist. Gradle
        // puts the jar somewhere below this folder.
        println!("cargo::rerun-if-changed=java/patchbukkit");
        println!("cargo::rustc-cfg=no_java_bridge");
        println!(
            "cargo::warning=This build can't run Java plugins, see crates/pumpkin-java/README.md"
        );
    }
    Ok(())
}
