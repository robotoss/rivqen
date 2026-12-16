# UniFFI 0.32.2 probe

<Badge type="tip" text="FACT" /> This test workspace has its own lockfile.
No product crate uses it. Its two panic functions are deliberate test inputs.
The host evidence comes from WP-09 S2 §1. The original host files were lost.

## Run

1. Open a shell in `tools/ffi-probe`.
2. Run `./run.sh generate` on Linux or macOS with Rust 1.99.1.
   This runs both Rust configurations and generates the three binding sets under `target/`.
3. For the host checks, use macOS with a JDK, Kotlin, and Swift 6.
4. Set `JNA_JAR` to the absolute path of the JNA 5.19.1 jar.
5. Run `./run.sh`. This includes step 2. Expect one Swift child process to
   stop and two Kotlin compilations to fail. The script checks the diagnostics.
   JNA can print the intentional callback errors. Check the script exit status.

## Evidence

<Badge type="tip" text="FACT" /> The Rust rows were measured in this workspace.
The host tools in the sandbox were NOT FOUND.

| Fact | Test | How measured |
|---|---|---|
| Enum variants do not change the function checksum | `enum_checksum_with_or_without_second_variant` | Read the exported `echo(Choice)` checksum with only `First` and with `Second` added. Both give 41376. |
| A Rust panic in a Result export gives an unexpected error | `panic_is_unexpected_error` | Call the generated `fallible` entry point. Check the status and the panic text. |
| Successful status and zero scalar returns give `Ok(())` and `false` | `zero_callback_returns` | Lift both returns with UniFFI’s callback converter. |
| A default RustBuffer fails to decode as a byte sequence | `zero_buffer_lacks_sequence_length` | Compare the default buffer with a four-byte zero length prefix. Only the latter gives an empty vector. |
| FACT (lost T-01, Mac host); re-run in T-08 | `Sample` in Probe.kt and main.swift | Check both fields in Kotlin `toString`, Swift description and Swift `dump`. |
| FACT (lost T-01, Mac host); re-run in T-08 | `bad-close` and `bad-message` in run.sh | Compile each Kotlin binding separately. Check for conflicts with AutoCloseable.close and the exception message. The normal Session uses shutdown. |
| FACT (lost T-01, Mac host); re-run in T-08 | `fallible`, `infallible` | Catch the Result panic in both hosts. Check that the Swift child stops on the non-Result panic. |
| FACT (lost T-01, Mac host); re-run in T-08 | `onCaller` | Compare the direct Observer callback with a call from a Rust thread. Check JVM thread identity and Swift main-thread membership. |
| FACT (lost T-01, Mac host); re-run in T-08 | `zeroScalar`, `emptyBytes` | Throw JVM AssertionError in signal, flag and bytes. Check for success, false and empty bytes, respectively. |

<Badge type="warning" text="RESEARCH" /> The lost JVM empty-byte result needs
verification. A default buffer lacks the length prefix. The JVM test checks the
historical result independently and fails if the binding propagates an error.
The Rust test alone cannot establish what JNA writes.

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
