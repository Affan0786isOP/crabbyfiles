# jniLibs — native PAKE library

`NativePake.kt` loads `libcrabby_nearby_jni.so` (the Rust crate
`crates/crabby-nearby-jni`, which runs crabby-core's PAKE state
machines). Build it per ABI with an Android NDK installed, e.g.:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
export ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/<version>
# Point cargo at the NDK clang linkers (or use cargo-ndk if available):
cargo build --release -p crabby-nearby-jni --target aarch64-linux-android
mkdir -p android/app/src/main/jniLibs/arm64-v8a
cp target/aarch64-linux-android/release/libcrabby_nearby_jni.so \
   android/app/src/main/jniLibs/arm64-v8a/
# Repeat for x86_64-linux-android -> jniLibs/x86_64/ (emulator).
```

No `.so` is checked in: it must be built with the same source as
the desktop core so the PAKE cannot drift. The JNI surface itself
is unit-tested on desktop (`cargo test -p crabby-nearby-jni`)
through a fake `JNINativeInterface` at the real vtable indices.
