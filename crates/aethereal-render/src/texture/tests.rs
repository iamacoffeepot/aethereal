//! A texture's check: its size and its bytes.

use super::*;

#[test]
fn a_texture_is_made_of_the_bytes_its_size_and_format_take() {
    // Catches a check that counts pixels for bytes, or a format's bytes wrong: the upload would read past the
    // pixels, or leave rows unwritten.
    let rgba = check(3, 2, TextureFormat::Rgba8, &[0; 24], 8192);
    let srgb = check(3, 2, TextureFormat::Rgba8Srgb, &[0; 24], 8192);
    let grey = check(3, 2, TextureFormat::R8, &[0; 6], 8192);
    let short = check(3, 2, TextureFormat::Rgba8, &[0; 6], 8192);

    assert_eq!([rgba, srgb, grey], [Ok(()), Ok(()), Ok(())]);
    assert_eq!(short, Err(TextureRefused::Pixels { bytes: 6, expected: 24 }));
}

#[test]
fn a_side_of_nothing_or_past_the_gpus_longest_is_refused() {
    // Catches a check that lets an empty texture through, which WebGPU refuses, or one longer than the GPU makes.
    let empty = check(0, 2, TextureFormat::R8, &[], 8192);
    let longest = check(8192, 1, TextureFormat::R8, &vec![0; 8192], 8192);
    let past = check(1, 8193, TextureFormat::R8, &vec![0; 8193], 8192);

    assert_eq!(empty, Err(TextureRefused::Size { width: 0, height: 2, most: 8192 }));
    assert_eq!(longest, Ok(()));
    assert_eq!(past, Err(TextureRefused::Size { width: 1, height: 8193, most: 8192 }));
}

#[test]
fn a_3d_texture_validates_dimensions_storage_format_budget_and_pixel_bytes() {
    // Catches 3D texture creation accepting zero or oversized dimensions, unsupported storage formats (`Rgba8Srgb`,
    // `R8`) when `writable` is true, volumes past the byte budget, or wrong payload sizes (including empty pixels on
    // non-writable volumes).
    let limits = (2048, MAX_TEXTURE_3D_BYTES);
    let rgba8_2x2x2 = vec![0_u8; 2 * 2 * 2 * 4];
    let f16_2x2x2 = vec![0_u8; 2 * 2 * 2 * 8];
    let r8_2x2x2 = vec![0_u8; 2 * 2 * 2];

    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba8, false, &rgba8_2x2x2, limits), Ok(()));
    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba8Srgb, false, &rgba8_2x2x2, limits), Ok(()));
    assert_eq!(check_3d((2, 2, 2), TextureFormat::R8, false, &r8_2x2x2, limits), Ok(()));
    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba16Float, false, &f16_2x2x2, limits), Ok(()));

    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba8, true, &[], limits), Ok(()));
    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba16Float, true, &[], limits), Ok(()));
    assert_eq!(check_3d((2, 2, 2), TextureFormat::Rgba16Float, true, &f16_2x2x2, limits), Ok(()));

    assert_eq!(
        check_3d((2, 2, 0), TextureFormat::Rgba8, false, &[], limits),
        Err(Texture3dRefused::Size { width: 2, height: 2, depth: 0, most: 2048 })
    );
    assert_eq!(
        check_3d((2, 2, 2049), TextureFormat::R8, false, &[], limits),
        Err(Texture3dRefused::Size { width: 2, height: 2, depth: 2049, most: 2048 })
    );
    assert_eq!(
        check_3d((2, 2, 2), TextureFormat::Rgba8Srgb, true, &[], limits),
        Err(Texture3dRefused::Format { format: TextureFormat::Rgba8Srgb })
    );
    assert_eq!(
        check_3d((2, 2, 2), TextureFormat::R8, true, &[], limits),
        Err(Texture3dRefused::Format { format: TextureFormat::R8 })
    );
    assert_eq!(
        check_3d((512, 512, 512), TextureFormat::Rgba16Float, true, &[], limits),
        Err(Texture3dRefused::Volume { bytes: 512_u64 * 512 * 512 * 8, most_bytes: MAX_TEXTURE_3D_BYTES })
    );
    assert_eq!(
        check_3d((2, 2, 2), TextureFormat::Rgba8, false, &[], limits),
        Err(Texture3dRefused::Pixels { bytes: 0, expected: 32 })
    );
    assert_eq!(
        check_3d((2, 2, 2), TextureFormat::Rgba16Float, true, &[0; 16], limits),
        Err(Texture3dRefused::Pixels { bytes: 16, expected: 64 })
    );
}
