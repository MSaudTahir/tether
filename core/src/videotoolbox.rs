//! Hardware H.264 decoding on macOS with VideoToolbox, for the scrcpy client. Frames come out as
//! IOSurface-backed `CVPixelBuffer`s (4:2:0 full range, the format GPUI draws directly), so they
//! go to the GPU without a copy.
//!
//! The few CoreMedia/VideoToolbox calls needed are declared here directly; the pixel buffer type is
//! `objc2-core-video`'s, at the version GPUI uses.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;

type OSStatus = i32;
type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CMFormatDescriptionRef = *const c_void;
type CMBlockBufferRef = *const c_void;
type CMSampleBufferRef = *const c_void;
type VTDecompressionSessionRef = *const c_void;
type CVImageBufferRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

type OutputCallback = unsafe extern "C" fn(*mut c_void, *mut c_void, OSStatus, u32, CVImageBufferRef, CMTime, CMTime);

#[repr(C)]
struct OutputCallbackRecord {
    callback: OutputCallback,
    refcon: *mut c_void,
}

#[repr(C)]
struct CFDictionaryCallBacks {
    _private: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorNull: CFAllocatorRef;
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: CFDictionaryCallBacks;
    static kCFTypeDictionaryValueCallBacks: CFDictionaryCallBacks;
    fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const CFDictionaryCallBacks,
        value_callbacks: *const CFDictionaryCallBacks,
    ) -> CFDictionaryRef;
    fn CFNumberCreate(allocator: CFAllocatorRef, kind: isize, value: *const c_void) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
    static kCVPixelBufferMetalCompatibilityKey: CFStringRef;
    static kCVPixelBufferIOSurfacePropertiesKey: CFStringRef;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_header_length: i32,
        out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFAllocatorRef,
        memory: *mut c_void,
        length: usize,
        block_allocator: CFAllocatorRef,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut CMBlockBufferRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data: CMBlockBufferRef,
        format: CMFormatDescriptionRef,
        samples: isize,
        timing_entries: isize,
        timing: *const c_void,
        size_entries: isize,
        sizes: *const usize,
        out: *mut CMSampleBufferRef,
    ) -> OSStatus;
}

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        format: CMFormatDescriptionRef,
        decoder_spec: CFDictionaryRef,
        image_attributes: CFDictionaryRef,
        callback: *const OutputCallbackRecord,
        out: *mut VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(
        session: VTDecompressionSessionRef,
        sample: CMSampleBufferRef,
        flags: u32,
        frame_refcon: *mut c_void,
        info_out: *mut u32,
    ) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
}

/// 'f420': 4:2:0, two planes, full range: what GPUI's surface shader expects.
const PIXEL_FORMAT: i32 = 0x3432_3066;
const CF_NUMBER_SINT32: isize = 3;

/// A decoded frame on the GPU, ready for GPUI's `surface()`.
pub struct PixelBuffer(pub CFRetained<CVPixelBuffer>);

// CoreVideo pixel buffers are reference counted and safe to hand between threads.
unsafe impl Send for PixelBuffer {}

/// Decodes Annex-B H.264 (what scrcpy sends) one access unit at a time.
pub struct Decoder {
    session: VTDecompressionSessionRef,
    format: CMFormatDescriptionRef,
    /// The SPS and PPS the session was made for; new ones (e.g. after a rotation) need a new session.
    parameters: (Vec<u8>, Vec<u8>),
    /// Where the output callback puts the decoded frame (decoding is synchronous).
    output: Box<Option<PixelBuffer>>,
}

unsafe impl Send for Decoder {}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder { session: ptr::null(), format: ptr::null(), parameters: (Vec::new(), Vec::new()), output: Box::new(None) }
    }

    /// Decodes one packet (a config packet merged with a frame, or a frame). Returns the picture, if
    /// the packet completed one. Errors mean VideoToolbox can't decode this stream.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<PixelBuffer>, String> {
        let mut sps = None;
        let mut pps = None;
        let mut avcc = Vec::with_capacity(packet.len() + 16);
        for nal in nal_units(packet) {
            match nal.first().map(|b| b & 0x1f) {
                Some(7) => sps = Some(nal),
                Some(8) => pps = Some(nal),
                Some(9) | None => {} // access unit delimiters
                Some(_) => {
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
            }
        }
        if let (Some(sps), Some(pps)) = (sps, pps) {
            if self.session.is_null() || self.parameters.0 != sps || self.parameters.1 != pps {
                self.start(sps, pps)?;
            }
        }
        if self.session.is_null() || avcc.is_empty() {
            return Ok(None);
        }
        unsafe {
            let mut block: CMBlockBufferRef = ptr::null();
            let status = CMBlockBufferCreateWithMemoryBlock(
                ptr::null(),
                avcc.as_mut_ptr().cast(),
                avcc.len(),
                kCFAllocatorNull, // the data stays ours; decoding finishes before it's dropped
                ptr::null(),
                0,
                avcc.len(),
                0,
                &mut block,
            );
            if status != 0 {
                return Err(format!("CMBlockBufferCreateWithMemoryBlock: {status}"));
            }
            let mut sample: CMSampleBufferRef = ptr::null();
            let size = avcc.len();
            let status = CMSampleBufferCreateReady(ptr::null(), block, self.format, 1, 0, ptr::null(), 1, &size, &mut sample);
            CFRelease(block);
            if status != 0 {
                return Err(format!("CMSampleBufferCreateReady: {status}"));
            }
            let mut info = 0u32;
            let status = VTDecompressionSessionDecodeFrame(self.session, sample, 0, ptr::null_mut(), &mut info);
            CFRelease(sample);
            if status != 0 {
                // A damaged frame; the next key frame recovers.
                eprintln!("VTDecompressionSessionDecodeFrame: {status}");
            }
        }
        Ok(self.output.take())
    }

    fn start(&mut self, sps: &[u8], pps: &[u8]) -> Result<(), String> {
        self.stop();
        unsafe {
            let pointers = [sps.as_ptr(), pps.as_ptr()];
            let sizes = [sps.len(), pps.len()];
            let mut format: CMFormatDescriptionRef = ptr::null();
            let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(ptr::null(), 2, pointers.as_ptr(), sizes.as_ptr(), 4, &mut format);
            if status != 0 {
                return Err(format!("CMVideoFormatDescriptionCreateFromH264ParameterSets: {status}"));
            }

            let pixel_format = CFNumberCreate(ptr::null(), CF_NUMBER_SINT32, (&PIXEL_FORMAT as *const i32).cast());
            let no_keys: [CFTypeRef; 0] = [];
            let iosurface = CFDictionaryCreate(ptr::null(), no_keys.as_ptr(), no_keys.as_ptr(), 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            let keys = [kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferIOSurfacePropertiesKey];
            let values = [pixel_format, kCFBooleanTrue, iosurface];
            let attributes = CFDictionaryCreate(ptr::null(), keys.as_ptr(), values.as_ptr(), 3, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            CFRelease(pixel_format);
            CFRelease(iosurface);

            let record = OutputCallbackRecord { callback: on_output, refcon: (&mut *self.output as *mut Option<PixelBuffer>).cast() };
            let mut session: VTDecompressionSessionRef = ptr::null();
            let status = VTDecompressionSessionCreate(ptr::null(), format, ptr::null(), attributes, &record, &mut session);
            CFRelease(attributes);
            if status != 0 {
                CFRelease(format);
                return Err(format!("VTDecompressionSessionCreate: {status}"));
            }
            self.session = session;
            self.format = format;
        }
        self.parameters = (sps.to_vec(), pps.to_vec());
        Ok(())
    }

    fn stop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                VTDecompressionSessionInvalidate(self.session);
                CFRelease(self.session);
                self.session = ptr::null();
            }
            if !self.format.is_null() {
                CFRelease(self.format);
                self.format = ptr::null();
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe extern "C" fn on_output(refcon: *mut c_void, _: *mut c_void, status: OSStatus, _: u32, image: CVImageBufferRef, _: CMTime, _: CMTime) {
    let Some(image) = NonNull::new(image.cast::<CVPixelBuffer>()) else { return };
    if status != 0 {
        return;
    }
    let output = unsafe { &mut *refcon.cast::<Option<PixelBuffer>>() };
    // The callback only lends the buffer: retain it to keep it.
    *output = Some(PixelBuffer(unsafe { CFRetained::retain(image) }));
}

/// Splits Annex-B data on its start codes (00 00 01 or 00 00 00 01).
fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
        // A 4-byte start code leaves a zero before the next 3-byte one.
        while end > start && data[end - 1] == 0 && n + 1 < starts.len() {
            end -= 1;
        }
        if end > start {
            units.push(&data[start..end]);
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::nal_units;

    #[test]
    fn splits_annex_b() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5];
        let units = nal_units(&data);
        assert_eq!(units, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 4, 5][..]]);
    }
}
