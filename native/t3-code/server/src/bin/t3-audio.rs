//! Private child process for the two version-pinned speech runtimes.
//! Keep GPU state, FFI and destructors out of the UI and server. No IPC
//! sockets, API keys, user profile or network services are opened here.
#![deny(unsafe_op_in_unsafe_fn)]
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    io::{Read, Write},
    path::Path,
    ptr::{null, null_mut},
};

type Handle = *mut c_void;
type Str = *const c_char;
type Audio = (Value, Vec<f32>);

fn field<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input[key].as_str().context("Missing worker parameter")
}
fn string(input: &Value, key: &str) -> Result<CString> {
    Ok(CString::new(field(input, key)?)?)
}
fn optional(input: &Value, key: &str) -> Result<Option<CString>> {
    Ok(input[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(CString::new)
        .transpose()?)
}
fn pointer(text: &Option<CString>) -> Str {
    text.as_ref().map_or(null(), |s| s.as_ptr())
}

// SAFETY: the caller must pass a null or library-owned NUL-terminated
// string before the next operation on its parent handle.
unsafe fn copy(text: Str) -> String {
    if text.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

macro_rules! bindings {
    ($prefix:literal; $($name:ident($($in:ty),*) $(-> $ret:ty)?;)+) => {
        struct Api<'lib> {
            $($name:libloading::Symbol<'lib,unsafe extern "C" fn($($in),*) $(-> $ret)?>,)+
        }
        impl<'lib> Api<'lib> {
            // Only the matching release from the fork's checksum manifest
            // is loaded. The lifetime also prevents early dlclose.
            unsafe fn bind(lib:&'lib Library)->Result<Self> {
                Ok(Self{
                    $($name:unsafe{lib.get(concat!($prefix,stringify!($name),"\0").as_bytes())?},)+
                })
            }
        }
    };
}

#[path = "t3-audio/synthesis.rs"]
mod synthesis;
#[path = "t3-audio/transcribe.rs"]
mod transcribe;

fn read(reader: &mut impl Read) -> Result<Option<Audio>> {
    let mut header = [0; 8];
    if reader.read(&mut header[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut header[1..])?;
    let len = u32::from_le_bytes(header[..4].try_into()?) as usize;
    let samples = u32::from_le_bytes(header[4..].try_into()?) as usize;
    ensure!(
        len <= 1024 * 1024 && samples <= 4_800_000,
        "Input exceeds worker limits"
    );
    let mut meta = vec![0; len];
    reader.read_exact(&mut meta)?;
    let mut bytes = vec![0; samples * 4];
    reader.read_exact(&mut bytes)?;
    let pcm: Vec<_> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| f32::from_le_bytes(*v))
        .collect();
    ensure!(pcm.iter().all(|v| v.is_finite()), "Invalid samples");
    Ok(Some((serde_json::from_slice(&meta)?, pcm)))
}

fn reply(writer: &mut impl Write, result: Result<Audio>) -> Result<()> {
    let (msg, samples) = match result {
        Ok(audio) => audio,
        Err(error) => (json!({"error":error.to_string()}), Vec::new()),
    };
    let bytes = serde_json::to_vec(&msg)?;
    writer.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
    writer.write_all(&u32::try_from(samples.len())?.to_le_bytes())?;
    writer.write_all(&bytes)?;
    for sample in samples {
        writer.write_all(&sample.to_le_bytes())?;
    }
    writer.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().context("Private T3 audio worker")?;
    let path = args.next().context("Missing library")?;
    ensure!(
        Path::new(&path).is_absolute() && args.next().is_none(),
        "Invalid library path"
    );
    // SAFETY: the launcher checks the pinned archive before extracting to
    // a private directory. No search by library name or client supplied URL.
    let lib = unsafe { Library::new(path)? };
    let mut reader = std::io::stdin().lock();
    let mut writer = std::io::BufWriter::new(std::io::stdout().lock());
    match action.to_str() {
        Some("transcribe") => {
            let mut engine = transcribe::Engine::new(&lib)?;
            while let Some((message, pcm)) = read(&mut reader)? {
                reply(
                    &mut writer,
                    engine.handle(&message, &pcm).map(|v| (v, Vec::new())),
                )?;
            }
        }
        Some("speak") => {
            let mut engine = synthesis::Engine::new(&lib)?;
            while let Some((message, pcm)) = read(&mut reader)? {
                reply(&mut writer, engine.handle(&message, &pcm))?;
            }
        }
        _ => bail!("Unknown audio worker"),
    }
    Ok(())
}
