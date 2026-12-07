//! SQLCipher's crypto provider, in Rust: AES-256-CBC, HMAC-SHA1/256/512 and PBKDF2 from the
//! RustCrypto crates the engine already uses. SQLCipher calls `mosaik_sqlcipher_provider` once,
//! at its first start (named by LIBSQLITE3_FLAGS in .cargo/config.toml), and asks it for every
//! page it reads or writes. The files it makes are standard SQLCipher 4 databases.

use std::ffi::{c_char, c_int, c_void};

use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::NoPadding};
use hmac::{Hmac, Mac};

const SQLITE_OK: c_int = 0;
const SQLITE_ERROR: c_int = 1;

// sqlcipher.h
const ENCRYPT: c_int = 1;
const SHA1: c_int = 0;
const SHA256: c_int = 1;
const SHA512: c_int = 2;

/// `struct sqlcipher_provider` (SQLCipher 4.20, the version of the sqlcipher-src crate).
#[repr(C)]
pub struct Provider {
    init: Option<unsafe extern "C" fn() -> c_int>,
    shutdown: Option<unsafe extern "C" fn()>,
    get_provider_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    add_random: Option<unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int>,
    random: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int>,
    #[allow(clippy::type_complexity)]
    hmac: Option<unsafe extern "C" fn(*mut c_void, c_int, *const u8, c_int, *const u8, c_int, *const u8, c_int, *mut u8) -> c_int>,
    #[allow(clippy::type_complexity)]
    kdf: Option<unsafe extern "C" fn(*mut c_void, c_int, *const u8, c_int, *const u8, c_int, c_int, c_int, *mut u8) -> c_int>,
    #[allow(clippy::type_complexity)]
    cipher: Option<unsafe extern "C" fn(*mut c_void, c_int, *const u8, c_int, *const u8, *const u8, c_int, *mut u8) -> c_int>,
    get_cipher: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    get_key_sz: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    get_iv_sz: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    get_block_sz: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    get_hmac_sz: Option<unsafe extern "C" fn(*mut c_void, c_int) -> c_int>,
    ctx_init: Option<unsafe extern "C" fn(*mut *mut c_void) -> c_int>,
    ctx_free: Option<unsafe extern "C" fn(*mut *mut c_void) -> c_int>,
    fips_status: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    get_provider_version: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    next: *mut Provider,
}

/// Fills SQLCipher's provider with ours (SQLCIPHER_CRYPTO_CUSTOM). `next` is SQLCipher's.
///
/// # Safety
/// `p` is the provider SQLCipher allocated for it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mosaik_sqlcipher_provider(p: *mut Provider) -> c_int {
    if p.is_null() {
        return SQLITE_ERROR;
    }
    // SAFETY: SQLCipher hands a writable provider; each field is written on its own, `next`
    // left to sqlcipher_register_provider.
    unsafe {
        (*p).init = None;
        (*p).shutdown = None;
        (*p).get_provider_name = Some(name);
        (*p).add_random = Some(add_random);
        (*p).random = Some(random);
        (*p).hmac = Some(hmac);
        (*p).kdf = Some(kdf);
        (*p).cipher = Some(cipher);
        (*p).get_cipher = Some(cipher_name);
        (*p).get_key_sz = Some(key_size);
        (*p).get_iv_sz = Some(block_size);
        (*p).get_block_sz = Some(block_size);
        (*p).get_hmac_sz = Some(hmac_size);
        (*p).ctx_init = Some(ctx_init);
        (*p).ctx_free = Some(ctx_free);
        (*p).fips_status = Some(fips_status);
        (*p).get_provider_version = Some(version);
    }
    SQLITE_OK
}

/// Kept referenced, so every link (the app's library, the desktop's program, the tests) keeps
/// the provider SQLCipher looks for.
pub(crate) fn linked() -> usize {
    mosaik_sqlcipher_provider as *const () as usize
}

unsafe extern "C" fn name(_: *mut c_void) -> *const c_char {
    c"rustcrypto".as_ptr()
}

unsafe extern "C" fn version(_: *mut c_void) -> *const c_char {
    c"1".as_ptr()
}

unsafe extern "C" fn cipher_name(_: *mut c_void) -> *const c_char {
    c"aes-256-cbc".as_ptr()
}

unsafe extern "C" fn key_size(_: *mut c_void) -> c_int {
    32
}

unsafe extern "C" fn block_size(_: *mut c_void) -> c_int {
    16
}

unsafe extern "C" fn hmac_size(_: *mut c_void, algorithm: c_int) -> c_int {
    match algorithm {
        SHA1 => 20,
        SHA256 => 32,
        SHA512 => 64,
        _ => 0,
    }
}

unsafe extern "C" fn ctx_init(_: *mut *mut c_void) -> c_int {
    SQLITE_OK
}

unsafe extern "C" fn ctx_free(_: *mut *mut c_void) -> c_int {
    SQLITE_OK
}

unsafe extern "C" fn fips_status(_: *mut c_void) -> c_int {
    0
}

/// The system's generator needs no seeding.
unsafe extern "C" fn add_random(_: *mut c_void, _: *const c_void, _: c_int) -> c_int {
    SQLITE_OK
}

unsafe extern "C" fn random(_: *mut c_void, buffer: *mut c_void, length: c_int) -> c_int {
    let Some(out) = (unsafe { slice_mut(buffer as *mut u8, length) }) else { return SQLITE_ERROR };
    if getrandom::getrandom(out).is_ok() { SQLITE_OK } else { SQLITE_ERROR }
}

/// SAFETY (callers): `ptr` points to `len` bytes for the call's length, or `len` is 0.
unsafe fn slice<'a>(ptr: *const u8, len: c_int) -> Option<&'a [u8]> {
    let len = usize::try_from(len).ok()?;
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(ptr, len) })
}

unsafe fn slice_mut<'a>(ptr: *mut u8, len: c_int) -> Option<&'a mut [u8]> {
    let len = usize::try_from(len).ok()?;
    if len == 0 {
        return Some(&mut []);
    }
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
}

fn mac<M: Mac + hmac::digest::KeyInit>(key: &[u8], a: &[u8], b: Option<&[u8]>, out: *mut u8) -> c_int {
    let Ok(mut m) = <M as hmac::digest::KeyInit>::new_from_slice(key) else { return SQLITE_ERROR };
    m.update(a);
    if let Some(b) = b {
        m.update(b);
    }
    let tag = m.finalize().into_bytes();
    // SAFETY: SQLCipher's output buffer holds get_hmac_sz bytes.
    unsafe { std::ptr::copy_nonoverlapping(tag.as_ptr(), out, tag.len()) };
    SQLITE_OK
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn hmac(
    _: *mut c_void,
    algorithm: c_int,
    key: *const u8,
    key_sz: c_int,
    input: *const u8,
    in_sz: c_int,
    input2: *const u8,
    in2_sz: c_int,
    out: *mut u8,
) -> c_int {
    if input.is_null() || out.is_null() {
        return SQLITE_ERROR;
    }
    let (Some(key), Some(a)) = (unsafe { slice(key, key_sz) }, unsafe { slice(input, in_sz) }) else { return SQLITE_ERROR };
    let b = if input2.is_null() {
        None
    } else {
        match unsafe { slice(input2, in2_sz) } {
            Some(b) => Some(b),
            None => return SQLITE_ERROR,
        }
    };
    match algorithm {
        SHA1 => mac::<Hmac<sha1::Sha1>>(key, a, b, out),
        SHA256 => mac::<Hmac<sha2::Sha256>>(key, a, b, out),
        SHA512 => mac::<Hmac<sha2::Sha512>>(key, a, b, out),
        _ => SQLITE_ERROR,
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn kdf(
    _: *mut c_void,
    algorithm: c_int,
    pass: *const u8,
    pass_sz: c_int,
    salt: *const u8,
    salt_sz: c_int,
    workfactor: c_int,
    key_sz: c_int,
    key: *mut u8,
) -> c_int {
    let (Some(pass), Some(salt), Some(out)) = (unsafe { slice(pass, pass_sz) }, unsafe { slice(salt, salt_sz) }, unsafe { slice_mut(key, key_sz) }) else {
        return SQLITE_ERROR;
    };
    let Ok(rounds) = u32::try_from(workfactor) else { return SQLITE_ERROR };
    if rounds == 0 {
        return SQLITE_ERROR;
    }
    match algorithm {
        SHA1 => pbkdf2::pbkdf2_hmac::<sha1::Sha1>(pass, salt, rounds, out),
        SHA256 => pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pass, salt, rounds, out),
        SHA512 => pbkdf2::pbkdf2_hmac::<sha2::Sha512>(pass, salt, rounds, out),
        _ => return SQLITE_ERROR,
    }
    SQLITE_OK
}

/// AES-256-CBC without padding (SQLCipher hands whole blocks).
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn cipher(
    _: *mut c_void,
    mode: c_int,
    key: *const u8,
    key_sz: c_int,
    iv: *const u8,
    input: *const u8,
    in_sz: c_int,
    out: *mut u8,
) -> c_int {
    if key_sz != 32 || iv.is_null() || input.is_null() || out.is_null() {
        return SQLITE_ERROR;
    }
    let (Some(key), Some(iv)) = (unsafe { slice(key, 32) }, unsafe { slice(iv, 16) }) else { return SQLITE_ERROR };
    let Ok(len) = usize::try_from(in_sz) else { return SQLITE_ERROR };
    if len % 16 != 0 {
        return SQLITE_ERROR;
    }
    // SAFETY: both buffers hold in_sz bytes; copy (not slices of both) as they may overlap.
    unsafe { std::ptr::copy(input, out, len) };
    let Some(buf) = (unsafe { slice_mut(out, in_sz) }) else { return SQLITE_ERROR };
    let done = if mode == ENCRYPT {
        cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv).ok().and_then(|c| c.encrypt_padded::<NoPadding>(buf, len).ok().map(|_| ()))
    } else {
        cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).ok().and_then(|c| c.decrypt_padded::<NoPadding>(buf).ok().map(|_| ()))
    };
    if done.is_some() { SQLITE_OK } else { SQLITE_ERROR }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NIST SP 800-38A F.2.5 (CBC-AES256.Encrypt), first two blocks, through the C interface.
    #[test]
    fn aes_cbc_matches_nist() {
        let key = hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        let iv = hex("000102030405060708090a0b0c0d0e0f");
        let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let want = hex("f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d");
        let mut out = vec![0u8; 32];
        let rc = unsafe { cipher(std::ptr::null_mut(), ENCRYPT, key.as_ptr(), 32, iv.as_ptr(), plain.as_ptr(), 32, out.as_mut_ptr()) };
        assert_eq!((rc, &out), (SQLITE_OK, &want));
        let mut back = vec![0u8; 32];
        let rc = unsafe { cipher(std::ptr::null_mut(), 0, key.as_ptr(), 32, iv.as_ptr(), out.as_ptr(), 32, back.as_mut_ptr()) };
        assert_eq!((rc, back), (SQLITE_OK, plain));
    }

    /// RFC 4231 test case 2, HMAC-SHA256 ("Jefe"), its message given in two parts.
    #[test]
    fn hmac_matches_rfc4231() {
        let mut out = [0u8; 32];
        let (a, b) = (b"what do ya want ", b"for nothing?");
        let rc = unsafe { hmac(std::ptr::null_mut(), SHA256, b"Jefe".as_ptr(), 4, a.as_ptr(), a.len() as c_int, b.as_ptr(), b.len() as c_int, out.as_mut_ptr()) };
        assert_eq!(rc, SQLITE_OK);
        assert_eq!(out.to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
