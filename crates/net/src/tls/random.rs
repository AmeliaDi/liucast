use crate::NetError;

pub(crate) fn fill_random(output: &mut [u8]) -> Result<(), NetError> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(output))
            .map_err(|error| NetError::Io(format!("secure random source failed: {error}")))
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;

        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                algorithm: *mut c_void,
                buffer: *mut u8,
                length: u32,
                flags: u32,
            ) -> i32;
        }

        let length = u32::try_from(output.len())
            .map_err(|_| NetError::Unsupported("random request larger than u32"))?;
        // SAFETY: the output slice is writable for exactly `length` bytes, and
        // a null algorithm handle with BCRYPT_USE_SYSTEM_PREFERRED_RNG selects
        // the operating system CSPRNG. This is OS entropy, not a TLS backend.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                output.as_mut_ptr(),
                length,
                0x0000_0002,
            )
        };
        if status < 0 {
            return Err(NetError::Io(format!(
                "BCryptGenRandom failed with 0x{status:08x}"
            )));
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = output;
        Err(NetError::Unsupported("secure random source on this OS"))
    }
}
