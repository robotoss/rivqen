# UniFFI 0.32.2 probe

<Badge type="tip" text="FACT" /> This test workspace has its own lockfile.
No product crate uses it. Its two panic functions are deliberate test inputs.
This run checks the historical results in WP-09 S2 §1.

## Run

1. Open a shell in `tools/ffi-probe`.
2. Run `./run.sh generate` on Linux or macOS with Rust 1.99.1.
   This runs both Rust configurations and generates the three binding sets under `target/`.
3. For the host checks, use Linux or macOS with a JDK, Kotlin, and Swift 6.
4. Set `JNA_JAR` to the absolute path of the JNA 5.19.1 jar.
5. For a compiler without a bundled runtime, set `KOTLIN_STDLIB` to the
   absolute path of its standard library jar.
6. Run `./run.sh`. This includes step 2. Expect one Swift child process to
   stop and two Kotlin compilations to fail. The script checks the diagnostics.
   JNA can print the intentional callback errors. Check the script exit status.

## Evidence

<Badge type="tip" text="FACT" /> All rows below were measured on **2026-12-16**
on Linux aarch64 with Rust 1.99.1, OpenJDK 21.0.13.1, Kotlin 2.4.20,
JNA 5.19.1 and Swift 6.4.4. The JNA jar matched the Maven Central SHA-1
`ca303052cd617c1af2e2c8d344c98a706fb63143`.

The sandbox Kotlin wrapper lacks the Kotlin standard library dependency
`org.jetbrains:annotations:13.0`. For this run, the jar was in
`target/annotations.jar`. The compiler JVM loaded it through
`JAVA_TOOL_OPTIONS` with `-Xbootclasspath/a:$PWD/target/annotations.jar`
from this directory. The explicit classpath included the standard library
because the wrapper uses the last classpath argument.

| Measured result | Test | How measured |
|---|---|---|
| Adding an enum variant leaves the function checksum at 41376 | `enum_checksum_with_or_without_second_variant` | Read the exported `echo(Choice)` checksum with only `First` and with `Second` added. |
| A Rust panic in a Result export gives an unexpected error | `panic_is_unexpected_error` | Call the generated `fallible` entry point. Check the status and the panic text. |
| Successful status and zero scalar returns give `Ok(())` and `false` | `zero_callback_returns` | Lift both returns with UniFFI’s callback converter. |
| A default RustBuffer fails to decode as a byte sequence | `zero_buffer_lacks_sequence_length` | Compare the default buffer with a four-byte zero length prefix. Only the latter gives an empty vector. |
| Kotlin prints both fields | `Sample` in Probe.kt | Compare the full `toString()` with `Sample(label=marker, count=37)`. |
| Swift description and dump show both fields on Linux | `Sample` in main.swift | Search `String(describing:)` and captured `dump` output for marker and 37. |
| Kotlin rejects `close` and `message` | `bad-close` and `bad-message` | Compile separately. Check conflicting overloads for `close` and conflicting declarations for `Throwable.message`. Call `shutdown` in the positive case. |
| Both hosts catch the Result panic. Swift stops without Result | `fallible`, `infallible` | Check the caught panic text. The Swift child printed the panic and exited with status 133. |
| Direct callbacks stay on the caller thread. Rust-spawned callbacks use another thread | `onCaller` | Compare JVM thread identity and Swift main-thread membership in both paths. |
| JVM AssertionError gives `Ok(())` and `false` for scalar callbacks | `zeroScalar` | Throw from signal and flag. Check the call order and Rust’s combined result. |
| JVM AssertionError in a byte callback leads to Kotlin `InternalException` | `emptyBytes` | Return an empty ByteArray successfully. Then throw from bytes and check the missing length diagnostic `0 < 4`. |

<Badge type="tip" text="FACT" /> The byte result differs from the lost probe.
JNA logged the AssertionError. UniFFI tried to read a four-byte length from
zero bytes and panicked. The enclosing Result export caught the panic.
Kotlin received an exception. Only the successful control yielded an empty vector.

<Badge type="warning" text="RESEARCH" /> Repeat the Swift description and
dump checks on macOS. Linux Foundation and Apple Foundation can format values
differently. WP-09 S2 T-08 ran them on Linux only; the macOS run is the Mac
brief M-01 of WP-09 S3 (H-182, DL-261).

## Consequences

<Badge type="info" text="DESIGN" />

- Pass secrets as arguments. Redact Display and Debug for records with sensitive
  fields. Do not dump FFI values in Swift.
- Use `shutdown` (H-176). Avoid an error field named `message`. Return Result
  from exported methods. A panic is distinct from a declared ProbeError.
- Allow callbacks on attached JVM threads. Do not assume the UI thread.
  Require an explicit true result for key deletion. Validate key lengths.
- Regenerate bindings with the library. Function checksums cannot detect every
  change to an enum.
