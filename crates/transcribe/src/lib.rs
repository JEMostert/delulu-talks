//! Parakeet Ultra and Cohere Transcribe 2 (including Nano) on 16 kHz mono
//! audio through the vendored transcribe.cpp and delulu-engine's shared ggml.
//! Only `delulu-engine stt` links this crate.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::NonNull;

// whisper-rs-sys does the same: nothing here names llama-cpp-sys-2, and without
// this rustc would drop it and its ggml archives from the link line.
extern crate llama_cpp_sys_2;

#[repr(C)]
struct Handle {
    _private: [u8; 0],
}

type AbortCallback = unsafe extern "C" fn(*mut c_void) -> bool;

extern "C" {
    fn delulu_transcribe_load(
        path: *const c_char,
        arch: *const c_char,
        gpu: bool,
        threads: c_int,
        out: *mut *mut Handle,
        err: *mut c_char,
        len: usize,
    ) -> c_int;
    fn delulu_transcribe_run(
        handle: *mut Handle,
        samples: *const f32,
        n: c_int,
        language: *const c_char,
        vocabulary: *const *const c_char,
        n_vocabulary: i32,
        abort: Option<AbortCallback>,
        user: *mut c_void,
        text: *mut *const c_char,
        err: *mut c_char,
        len: usize,
    ) -> c_int;
    fn delulu_transcribe_backend(handle: *const Handle) -> *const c_char;
    fn delulu_transcribe_free(handle: *mut Handle);
    /// `sizeof(struct ggml_tensor)` as transcribe.cpp was compiled (layout.c).
    fn delulu_transcribe_tensor_size() -> usize;
    fn ggml_tensor_overhead() -> usize;
}

/// transcribe.cpp's status for an aborted run.
const ABORTED: c_int = 13;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The model or its backend could not be loaded.
    Load(String),
    /// A run failed.
    Run(String),
    /// The abort callback stopped the run.
    Aborted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Load(e) | Self::Run(e) => f.write_str(e),
            Self::Aborted => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for Error {}

/// A loaded model with its session; one run at a time.
struct Model {
    handle: NonNull<Handle>,
    gpu: bool,
}

// SAFETY: Model uniquely owns the handle. Runs require exclusive access,
// and the handle is freed once in Drop.
unsafe impl Send for Model {}

fn message(buffer: &[c_char]) -> String {
    // SAFETY: the shim always NUL-terminates the buffer (snprintf) or leaves it zeroed.
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// Parakeet Ultra, with per-clip vocabulary boosting.
pub struct Ultra(Model);

impl Ultra {
    /// Load a Parakeet GGUF with the requested GPU or CPU backend.
    pub fn load(path: &Path, gpu: bool, threads: usize) -> Result<Self, Error> {
        Model::load(path, c"parakeet", gpu, threads).map(Self)
    }

    pub fn on_gpu(&self) -> bool {
        self.0.gpu
    }

    /// The device name reported by transcribe.cpp, such as "Vulkan0" or "CPU".
    pub fn backend(&self) -> String {
        self.0.backend()
    }

    /// Decode 16 kHz mono audio, biasing toward these phrases for this run only.
    /// `abort` is asked between decoding steps.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        vocabulary: &[String],
        abort: impl FnMut() -> bool,
    ) -> Result<String, Error> {
        self.0
            .run(samples, None, &vocabulary_strings(vocabulary), abort)
    }
}

/// Cohere Transcribe 2 or Nano, with verbatim output.
pub struct Cohere(Model);

impl Cohere {
    /// Load a Cohere Transcribe 2 GGUF with the requested GPU or CPU backend.
    pub fn load(path: &Path, gpu: bool, threads: usize) -> Result<Self, Error> {
        Model::load(path, c"cohere_v2", gpu, threads).map(Self)
    }

    pub fn on_gpu(&self) -> bool {
        self.0.gpu
    }

    /// The device name reported by transcribe.cpp, such as "Metal" or "CPU".
    pub fn backend(&self) -> String {
        self.0.backend()
    }

    /// Decode 16 kHz mono audio with a model language code (e.g. `"en"`).
    /// `None` lets the model choose for this clip. Cancellation is polled
    /// between decoding steps.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        language: Option<&str>,
        cancelled: impl FnMut() -> bool,
    ) -> Result<String, Error> {
        let language = language
            .map(CString::new)
            .transpose()
            .map_err(|_| Error::Run("language contains a NUL byte".into()))?;
        self.0.run(samples, language.as_deref(), &[], cancelled)
    }
}

impl Model {
    fn load(path: &Path, arch: &CStr, gpu: bool, threads: usize) -> Result<Self, Error> {
        if !tensor_layout_matches() {
            return Err(Error::Load(
                "delulu-engine was built with a ggml whose GGML_MAX_NAME differs from \
                 transcribe.cpp's; rebuild llama-cpp-sys-2 (cargo clean -p llama-cpp-sys-2)"
                    .into(),
            ));
        }
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error::Load("model path contains a NUL byte".into()))?;
        let mut handle = std::ptr::null_mut();
        let mut err = [0 as c_char; 256];
        // SAFETY: valid C string and out pointers; the shim writes at most `len` bytes.
        let status = unsafe {
            delulu_transcribe_load(
                path.as_ptr(),
                arch.as_ptr(),
                gpu,
                threads as c_int,
                &mut handle,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        match NonNull::new(handle) {
            Some(handle) if status == 0 => Ok(Self { handle, gpu }),
            _ => Err(Error::Load(message(&err))),
        }
    }

    fn backend(&self) -> String {
        // SAFETY: the shim returns a string owned by the model, never NULL.
        unsafe { CStr::from_ptr(delulu_transcribe_backend(self.handle.as_ptr())) }
            .to_string_lossy()
            .into_owned()
    }

    fn run(
        &mut self,
        samples: &[f32],
        language: Option<&CStr>,
        terms: &[CString],
        mut abort: impl FnMut() -> bool,
    ) -> Result<String, Error> {
        unsafe extern "C" fn trampoline(user: *mut c_void) -> bool {
            // SAFETY: `user` is the `&mut dyn FnMut` below, alive for the whole run.
            let abort = unsafe { &mut *(user as *mut &mut dyn FnMut() -> bool) };
            abort()
        }
        let n = c_int::try_from(samples.len()).map_err(|_| Error::Run("clip too long".into()))?;
        let pointers: Vec<_> = terms.iter().map(|term| term.as_ptr()).collect();
        let count =
            i32::try_from(pointers.len()).map_err(|_| Error::Run("too many terms".into()))?;
        let mut abort: &mut dyn FnMut() -> bool = &mut abort;
        let mut text = std::ptr::null();
        let mut err = [0 as c_char; 256];
        // SAFETY: `samples` holds `n` floats; the callback and its data outlive the
        // call, after which the shim removes the callback. All C strings and
        // the pointer array live through the synchronous transcribe_run.
        let status = unsafe {
            delulu_transcribe_run(
                self.handle.as_ptr(),
                samples.as_ptr(),
                n,
                language.map_or(std::ptr::null(), CStr::as_ptr),
                if pointers.is_empty() {
                    std::ptr::null()
                } else {
                    pointers.as_ptr()
                },
                count,
                Some(trampoline),
                &mut abort as *mut &mut dyn FnMut() -> bool as *mut c_void,
                &mut text,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        match status {
            0 if !text.is_null() => {
                // SAFETY: the text is owned by the session until the next run.
                Ok(unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned())
            }
            ABORTED => Err(Error::Aborted),
            _ => Err(Error::Run(message(&err))),
        }
    }
}

// Skip malformed entries individually so a stray NUL cannot lose the clip.
fn vocabulary_strings(vocabulary: &[String]) -> Vec<CString> {
    vocabulary
        .iter()
        .map(|term| term.trim())
        .filter(|term| !term.is_empty())
        .filter_map(|term| CString::new(term).ok())
        .collect()
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: the handle came from delulu_transcribe_load and is freed once.
        unsafe { delulu_transcribe_free(self.handle.as_ptr()) }
    }
}

#[repr(C)]
struct InitParams {
    mem_size: usize,
    mem_buffer: *mut c_void,
    no_alloc: bool,
}

extern "C" {
    fn ggml_init(params: InitParams) -> *mut c_void;
    fn ggml_new_tensor_1d(ctx: *mut c_void, kind: c_int, n: i64) -> *mut c_void;
    fn ggml_get_mem_buffer(ctx: *const c_void) -> *mut c_void;
    fn ggml_free(ctx: *mut c_void);
}

/// transcribe.cpp and the linked ggml agree on `struct ggml_tensor`, which
/// `GGML_MAX_NAME` changes. A stale build cache can break that, and a model loaded
/// then would corrupt memory.
pub fn tensor_layout_matches() -> bool {
    const GGML_TYPE_F32: c_int = 0;
    // SAFETY: a tiny no-alloc context, freed again; the probe only returns a size.
    unsafe {
        let ctx = ggml_init(InitParams {
            mem_size: 4 * ggml_tensor_overhead(),
            mem_buffer: std::ptr::null_mut(),
            no_alloc: true,
        });
        if ctx.is_null() {
            return false;
        }
        // A tensor's offset in a fresh context is the object header; the overhead
        // is header plus tensor.
        let tensor = ggml_new_tensor_1d(ctx, GGML_TYPE_F32, 1);
        let header = (tensor as usize).wrapping_sub(ggml_get_mem_buffer(ctx) as usize);
        let in_ggml = ggml_tensor_overhead() - header;
        ggml_free(ctx);
        in_ggml == delulu_transcribe_tensor_size()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_preserves_phrase_boundaries_and_skips_invalid_c_strings() {
        let terms = vocabulary_strings(&[
            " T3 Code ".into(),
            " ".into(),
            "bad\0term".into(),
            "café".into(),
        ]);
        assert_eq!(
            terms,
            [
                CString::new("T3 Code").unwrap(),
                CString::new("café").unwrap()
            ]
        );
        assert!(vocabulary_strings(&[]).is_empty());
    }

    /// Fails when transcribe.cpp was compiled without the GGML_MAX_NAME the linked
    /// ggml uses (shared-ggml.cmake missing, or a stale build cache).
    #[test]
    fn transcribe_and_the_linked_ggml_agree_on_tensor_layout() {
        assert!(tensor_layout_matches());
    }

    #[test]
    fn a_missing_model_is_a_load_error() {
        let path = Path::new("/nonexistent/model.gguf");
        for err in [
            Ultra::load(path, false, 1).err(),
            Cohere::load(path, false, 1).err(),
        ] {
            assert!(
                matches!(err, Some(Error::Load(ref m)) if !m.is_empty()),
                "{err:?}"
            );
        }
    }
}
