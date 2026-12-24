// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

//! Host JVM smoke test. Build this file once as a test-only cdylib
//! (FFI boundary section 8). No fixture export in the SDK.
#![cfg(all(feature = "jni", not(miri)))]
#![allow(unsafe_code, clippy::unwrap_used)]

#[cfg(not(test))]
#[unsafe(no_mangle)]
extern "system" fn Java_dev_rivqen_NativeStream_fixture(_: *mut (), _: *mut ()) -> u64 {
    use rivqen_ffi::abi::StreamRegistry;
    use rivqen_stream::StreamLimits;
    // One registry for the lifetime of this test JVM.
    let registry = Box::new(StreamRegistry::new(1));
    let Ok(handle) = registry.open(StreamLimits {
        prefix_buffer_bytes: 1,
        max_chunk_bytes: 2,
    }) else {
        return 0;
    };
    if handle.raw() != 1 {
        return 0;
    }
    Box::into_raw(registry) as u64
}

#[test]
#[ignore = "requires JDK 21 and RQ_JNI_FIXTURE pointing to the fixture cdylib"]
fn ffi_jni_host() {
    let dir = std::env::temp_dir().join(format!("rq-jni-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("NativeStream.java");
    std::fs::write(
        &source,
        r"
package dev.rivqen;
import java.nio.ByteBuffer;
final class NativeStream {
    static native long fixture();
    static native long readDirect(long r,long h,ByteBuffer b,int off,int len);
    static native long writeDirect(long r,long h,ByteBuffer b,int off,int len);
    static native long readArray(long r,long h,byte[] b,int off,int len);
    static native long writeArray(long r,long h,byte[] b,int off,int len);
    static native long available(long r,long h);
    static native int close(long r,long h);
    public static void main(String[] args) {
        System.load(args[0]);
        long r=fixture();
        assert r!=0;
        ByteBuffer b=ByteBuffer.allocateDirect(6);
        byte[] a={0,42,-1,7,9};
        assert writeArray(r,1,a,1,4)==2;
        assert writeArray(r,1,a,3,2)==1;
        assert writeArray(r,1,a,0,1)==(2L<<32);
        assert available(r,1)==2;
        assert readDirect(r,1,b.asReadOnlyBuffer(),0,1)==(-3L<<32);
        assert readDirect(r,1,ByteBuffer.allocate(4),0,1)==(-3L<<32);
        assert readDirect(r,1,b,5,2)==(-3L<<32);
        assert readArray(r,1,a,-1,1)==(-3L<<32);
        assert readArray(r,1,null,0,1)==(-3L<<32);
        assert readDirect(r,1,b,2,4)==2;
        assert b.get(2)==42 && b.get(3)==-1 && b.get(4)==0;
        assert writeDirect(r,1,b.asReadOnlyBuffer(),2,2)==2;
        assert readArray(r,1,a,1,3)==2;
        assert a[1]==7 && a[2]==42 && a[3]==7;
        assert available(r,1)==1;
        byte[] large=new byte[8*1024*1024];
        int off=large.length-5;
        large[off]=11; large[off+1]=12; large[off+2]=13;
        assert writeArray(r,1,large,off,6)==(-3L<<32);
        assert writeArray(r,1,large,off,5)==2;
        assert readArray(r,1,large,off,6)==(-3L<<32);
        java.util.Arrays.fill(large,(byte)99);
        assert readArray(r,1,large,off,5)==2;
        assert large[off-1]==99 && large[off]==-1 && large[off+1]==11 && large[off+2]==99;
        assert readArray(r,1,large,off,1)==1 && large[off]==12;
        assert close(r,1)==0 && close(r,1)==-1;
        assert available(r,1)==(-1L<<32);
    }
}
",
    )
    .unwrap();
    let status = std::process::Command::new("java")
        .args(["-ea", "-Xcheck:jni"])
        .arg(source)
        .arg(std::env::var_os("RQ_JNI_FIXTURE").unwrap())
        .status()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(status.success());
}
