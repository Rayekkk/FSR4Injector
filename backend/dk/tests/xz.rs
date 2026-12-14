// SPDX-License-Identifier: BSD-3-Clause
//! The xz decision of stage 2f (STANDARD, Rust): lzma-rust2 (pure Rust, Apache-2.0) reads DeckyLS's `.tar.xz` and
//! FSR4Injector's raw LZMA2 stream with the x86 BCJ filter, which lzma-rs lacks. The crate joins dk when the first
//! plugin needs it (2f-1); until then it is only a dev-dependency here.

use std::io::Read;

use sha2::Digest;

#[test]
fn a_tar_xz_reads_whole() {
    let packed = include_bytes!("../testdata/lsfg.tar.xz");
    let mut tar = vec![];
    lzma_rust2::XzReader::new(&packed[..], false)
        .read_to_end(&mut tar)
        .unwrap();
    assert_eq!(tar.len() % 512, 0);
    assert_eq!(&tar[257..262], b"ustar");
    let text = String::from_utf8_lossy(&tar);
    assert!(text.contains("lsfg/lib/liblsfg.txt") && text.contains("hello from lsfg\n"));
}

/// FSR4Injector's recipe for Adrenalin 26.10.1 (fsr4_dll.py RECIPES[0]).
const PACKED_SHA: &str = "820aeb5ad7e077e5a380551d9e604d0cae413c08c3576fa9002dfedf33b84be7";
const DLL_SHA: &str = "c33a287f3048bf02311cae430b6a977500b94ca7b315cd7bff751e6b03e483e3";

/// The 43 MiB packed range of AMD's installer, fetched by hand:
/// `curl -H "Referer: https://www.amd.com/" -r 857273233-902116240 -o packed.bin <the recipe's url>`, then
/// `DK_FSR4_PACKED=packed.bin cargo test --release --test xz -- --ignored`.
#[test]
#[ignore]
fn fsr4s_lzma2_with_x86_bcj_decodes_to_the_pinned_dll() {
    let path = std::env::var("DK_FSR4_PACKED").expect("DK_FSR4_PACKED names the packed range");
    let packed = std::fs::read(path).unwrap();
    assert_eq!(dk::fs::hex(&sha2::Sha256::digest(&packed)), PACKED_SHA);
    // the range ends inside its last chunk and the decoder reads whole chunks: zeros fill it, the DLL ends before them
    let input = packed.as_slice().chain(std::io::repeat(0).take(3 << 20));
    let lzma2 = lzma_rust2::Lzma2Reader::new(input, 1 << 24, None);
    let unpacked_offset: u64 = 1610612736;
    let mut stream =
        lzma_rust2::filter::bcj::BcjReader::new_x86(lzma2, (unpacked_offset % (1 << 32)) as usize);
    std::io::copy(&mut (&mut stream).take(124861144), &mut std::io::sink()).unwrap();
    let mut dll = vec![];
    (&mut stream).take(85684104).read_to_end(&mut dll).unwrap();
    assert_eq!(dll.len(), 85684104);
    assert_eq!(dk::fs::hex(&sha2::Sha256::digest(&dll)), DLL_SHA);
}
