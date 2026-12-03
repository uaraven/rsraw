use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

fn main() {
    let dir = env::var_os("OUT_DIR").unwrap();
    bindings(&dir);
    build(&dir);
}

// Recursively collect every .cpp file under `dir` into `out`.
fn collect_cpp(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_cpp(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "cpp") {
            out.push(path);
        }
    }
    Ok(())
}

/// Adds the OpenMP compile flags and returns the `cargo:` link directives.
/// The caller must print them *after* `compile()`, so that the OpenMP runtime
/// comes after `libraw` on the linker command line.
fn enable_openmp(libraw: &mut cc::Build) -> Vec<String> {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    println!("cargo:rerun-if-env-changed=LIBOMP_PREFIX");
    match target_os.as_str() {
        "macos" => {
            let prefix = env::var("LIBOMP_PREFIX")
                .ok()
                .or_else(|| {["/opt/homebrew/opt/libomp", "/usr/local/opt/libomp"]
                    .into_iter()
                    .find(|p| Path::new(p).exists())
                    .map(String::from)
                })
                .expect("libomp not found: set LIBOMP_PREFIX or install libomp with 'brew install libomp'");
            libraw.flag("-Xpreprocessor").flag("-fopenmp");
            libraw.include(format!("{prefix}/include"));
            libraw.define("LIBRAW_FORCE_OPENMP", None);
            vec![
                format!("cargo:rustc-link-search=native={prefix}/lib"),
                "cargo:rustc-link-lib=omp".to_string(),
            ]
        }
        "linux" => {
            libraw.flag("-fopenmp");
            let lib = if libraw.get_compiler().is_like_clang() { "omp" } else { "gomp" };
            vec![format!("cargo:rustc-link-lib={lib}")]
        }
        "android" => {
            libraw.flag("-fopenmp").flag("-static-openmp");
            vec!["cargo:rustc-link-lib=static=omp".to_string()]
        }
        other => panic!("the `openmp` feature is not supported on target OS `{other}`"),
    }
}

fn build(out_dir: impl AsRef<Path>) {
    let mut libraw = cc::Build::new();
    let compiler = libraw.get_compiler();
    if compiler.is_like_msvc() {
        panic!("MSVC is not supported");
    }

    libraw.cpp(true);
    libraw.include("LibRaw/");

    // Phase One-specific sources are not built (they need the proprietary
    // Phase One add-on code).
    const EXCLUDED: &[&str] = &["postprocessing_ph.cpp", "preprocessing_ph.cpp", "write_ph.cpp"];

    let mut sources = Vec::new();
    collect_cpp(Path::new("LibRaw/src"), &mut sources).expect("Couldn't scan LibRaw/src");
    sources.sort(); // deterministic build order
    for path in sources {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !EXCLUDED.contains(&name) {
            libraw.file(&path);
        }
    }
    println!("cargo:rerun-if-changed=LibRaw/src");

    libraw.warnings(false);
    libraw.extra_warnings(false);
    // do I really have to supress all of these?
    libraw.flag_if_supported("-Wno-format-truncation");
    libraw.flag_if_supported("-Wno-unused-result");
    libraw.flag_if_supported("-Wno-format-overflow");

    let openmp_link = if env::var_os("CARGO_FEATURE_OPENMP").is_some() {
        enable_openmp(&mut libraw)
    } else {
        Vec::new()
    };

    // thread safety
    libraw.flag("-pthread");
    libraw.compile("raw");

    println!(
        "cargo:rustc-link-search=native={}",
        out_dir.as_ref().join("lib").display()
    );
    println!("cargo:rustc-link-lib=static=raw");

    // OpenMP runtime goes after libraw (see `enable_openmp`).
    for directive in openmp_link {
        println!("{directive}");
    }
}

fn bindings(out_dir: impl AsRef<Path>) {
    let path = out_dir.as_ref().join("bindings.rs");
    let host = env::var("HOST").expect("HOST is not set");
    let target = env::var("TARGET").expect("TARGET is not set");

    // Cross builds (e.g. Android in CI) may not have a usable target sysroot
    // for clang/bindgen. Reuse the checked-in bindings in that case.
    if host != target {
        fs::copy("src/bindings.rs", &path).expect("Couldn't copy pregenerated bindings");
        return;
    }

    let bindings = bindgen::Builder::default()
        .header("LibRaw/libraw/libraw.h")
        .use_core()
        .ctypes_prefix("libc")
        .generate_comments(true)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .layout_tests(false)
        // API improvements
        .derive_eq(true)
        .no_partialeq("__darwin_pthread_handler_rec")
        .no_partialeq("_IO_FILE") // This is the unnamed struct with _close, _read, etc.
        .no_partialeq("_IO_cookie_io_functions_t")
        .no_partialeq("sigvec")
        .no_partialeq("libraw_callbacks_t")
        .no_partialeq("__sFILE")
        .size_t_is_usize(true)
        // these are never part of the API
        .blocklist_function("_.*")
        // consts creating duplications
        .blocklist_item("FP_NAN")
        .blocklist_item("FP_INFINITE")
        .blocklist_item("FP_ZERO")
        .blocklist_item("FP_SUBNORMAL")
        .blocklist_item("FP_NORMAL")
        // Rust doesn't support long double, and bindgen can't skip it
        // https://github.com/rust-lang/rust-bindgen/issues/1549
        .blocklist_function("acoshl")
        .blocklist_function("acosl")
        .blocklist_function("asinhl")
        .blocklist_function("asinl")
        .blocklist_function("atan2l")
        .blocklist_function("atanhl")
        .blocklist_function("atanl")
        .blocklist_function("cbrtl")
        .blocklist_function("ceill")
        .blocklist_function("copysignl")
        .blocklist_function("coshl")
        .blocklist_function("cosl")
        .blocklist_function("dreml")
        .blocklist_function("ecvt_r")
        .blocklist_function("erfcl")
        .blocklist_function("erfl")
        .blocklist_function("exp2l")
        .blocklist_function("expl")
        .blocklist_function("expm1l")
        .blocklist_function("fabsl")
        .blocklist_function("fcvt_r")
        .blocklist_function("fdiml")
        .blocklist_function("finitel")
        .blocklist_function("floorl")
        .blocklist_function("fmal")
        .blocklist_function("fmaxl")
        .blocklist_function("fminl")
        .blocklist_function("fmodl")
        .blocklist_function("frexpl")
        .blocklist_function("gammal")
        .blocklist_function("hypotl")
        .blocklist_function("ilogbl")
        .blocklist_function("isinfl")
        .blocklist_function("isnanl")
        .blocklist_function("j0l")
        .blocklist_function("j1l")
        .blocklist_function("jnl")
        .blocklist_function("ldexpl")
        .blocklist_function("lgammal")
        .blocklist_function("lgammal_r")
        .blocklist_function("llrintl")
        .blocklist_function("llroundl")
        .blocklist_function("log10l")
        .blocklist_function("log1pl")
        .blocklist_function("log2l")
        .blocklist_function("logbl")
        .blocklist_function("logl")
        .blocklist_function("lrintl")
        .blocklist_function("lroundl")
        .blocklist_function("modfl")
        .blocklist_function("nanl")
        .blocklist_function("nearbyintl")
        .blocklist_function("nextafterl")
        .blocklist_function("nexttoward")
        .blocklist_function("nexttowardf")
        .blocklist_function("nexttowardl")
        .blocklist_function("powl")
        .blocklist_function("qecvt")
        .blocklist_function("qecvt_r")
        .blocklist_function("qfcvt")
        .blocklist_function("qfcvt_r")
        .blocklist_function("qgcvt")
        .blocklist_function("remainderl")
        .blocklist_function("remquol")
        .blocklist_function("rintl")
        .blocklist_function("roundl")
        .blocklist_function("scalbl")
        .blocklist_function("scalblnl")
        .blocklist_function("scalbnl")
        .blocklist_function("significandl")
        .blocklist_function("sinhl")
        .blocklist_function("sinl")
        .blocklist_function("sqrtl")
        .blocklist_function("strtold")
        .blocklist_function("tanhl")
        .blocklist_function("tanl")
        .blocklist_function("tgammal")
        .blocklist_function("truncl")
        .blocklist_function("y0l")
        .blocklist_function("y1l")
        .blocklist_function("ynl")
        .generate()
        .expect("Unable to generate bindings");

    bindings
        .write_to_file(path)
        .expect("Couldn't write bindings!");
}
