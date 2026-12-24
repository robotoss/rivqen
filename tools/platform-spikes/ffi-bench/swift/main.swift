// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Swift harness CLI (run.sh starts one process per case, so the peak RSS of a case is its own):
//   swift-bench --selfcheck [--status <file>]
//   swift-bench --path <id> [--direction read|write] --size N --chunk N --warmup N --docs N
//               --out <case.json> [--status <file>]
// Exit 0 on success; 1 when a check fails (also a SHA-256 mismatch); 2 for a usage error.
// The same code is the iOS simulator app (run.sh ios-sim). `simctl launch` does not give the
// exit code, so --status writes "ok", "FAIL: ..." or "usage: ..." to a file. On iOS a file
// name without a leading "/" is in the Documents folder of the app (its data container).

import Foundation
import RqBenchC

func check(_ ok: Bool, _ what: String) throws {
  if !ok { throw BenchFailure(description: "self-check: \(what)") }
}

/// Error paths of the C ABI and the UniFFI path, and the percentile helper.
func selfCheck() throws {
  var buf = [UInt8](repeating: 0, count: 16)
  func read(_ h: OpaquePointer?, cap: Int? = nil) -> (Int32, Int) {
    var n = -1
    let rc = buf.withUnsafeMutableBufferPointer {
      rq_bench_read(h, $0.baseAddress, cap ?? $0.count, &n)
    }
    return (rc, n)
  }
  // Null and forged handles: an error code, not a crash.
  let forged = OpaquePointer(bitPattern: 0xdead_beef)
  for h in [nil, forged] {
    try check(read(h) == (RQ_BENCH_E_HANDLE, 0), "read bad handle")
    try check(rq_bench_close(h) == RQ_BENCH_E_HANDLE, "close bad handle")
  }
  try check(rq_bench_open(1, 0) == nil, "open chunk 0")
  try check(rq_bench_open(1, 65_537) == nil, "open chunk 65537")
  try check(rq_bench_open(UInt64.max, 1) == nil, "open size")
  // Short last chunk, end, close twice, read after close.
  let h = rq_bench_open(10, 4)
  try check(h != nil, "open")
  try check(read(h, cap: 0) == (RQ_BENCH_E_ARG, 0), "cap 0")
  try check(read(h) == (RQ_BENCH_OK, 4), "first read")
  try check(Array(buf[0..<4]) == [7, 38, 69, 100], "first bytes")
  try check(read(h) == (RQ_BENCH_OK, 4), "second read")
  try check(read(h) == (RQ_BENCH_OK, 2), "short last chunk")
  try check(read(h) == (RQ_BENCH_END, 0), "end")
  try check(read(h) == (RQ_BENCH_END, 0), "end again")
  try check(rq_bench_close(h) == RQ_BENCH_OK, "close")
  try check(rq_bench_close(h) == RQ_BENCH_E_HANDLE, "close twice")
  try check(read(h) == (RQ_BENCH_E_HANDLE, 0), "read after close")
  try check(cDocSha256(size: UInt64.max) == nil, "sha size limit")
  // UniFFI: a bad open is an empty stream.
  try check(openStream(size: 10, chunk: 0).nextChunk() == nil, "uniffi bad open")
  try check(openStream(size: 5, chunk: 4).nextChunk()?.count == 4, "uniffi first chunk")
  try check(docSha256(size: UInt64.max) == nil, "uniffi sha size limit")
  // Percentiles (nearest rank).
  let v = (1...1000).reversed().map { UInt64($0) }
  try check(try percentile(v[...], 50) == 500 && percentile(v[...], 95) == 950, "percentile 1000")
  try check(try percentile([3, 1, 2][...], 50) == 2, "percentile odd")
  try check(try percentile([4, 1, 3, 2][...], 50) == 2, "percentile even")
  try check(peakRssBytes() ?? 0 > 0, "peak RSS")
  try selfCheckWrite()
}

/// The write direction (WP-09 S1): the C header write calls and the UniFFI sink.
func selfCheckWrite() throws {
  func write(_ h: OpaquePointer?, _ bytes: [UInt8], len: Int? = nil) -> Int32 {
    bytes.withUnsafeBufferPointer { rq_bench_write(h, $0.baseAddress, len ?? $0.count) }
  }
  func finish(_ h: OpaquePointer?, cap: Int = 32) -> (Int32, [UInt8]) {
    var out = [UInt8](repeating: 0, count: 32)
    let rc = out.withUnsafeMutableBufferPointer { rq_bench_sink_finish(h, $0.baseAddress, cap) }
    return (rc, out)
  }
  let forged = OpaquePointer(bitPattern: 0xdead_beef)
  for h in [nil, forged] {
    try check(write(h, docBytes(4)) == RQ_BENCH_E_HANDLE, "write bad handle")
    try check(rq_bench_sink_check(h) == RQ_BENCH_E_HANDLE, "check bad handle")
    try check(finish(h).0 == RQ_BENCH_E_HANDLE, "finish bad handle")
  }
  try check(rq_bench_open_sink(1, 0) == nil, "open sink chunk 0")
  try check(rq_bench_open_sink(1, 65_537) == nil, "open sink chunk 65537")
  try check(rq_bench_open_sink(UInt64.max, 1) == nil, "open sink size")
  // A stream handle in a sink call and a sink handle in a stream call: a table miss.
  let stream = rq_bench_open(4, 4)
  let w = rq_bench_open_sink(10, 4)
  try check(stream != nil && w != nil, "open stream and sink")
  try check(write(stream, docBytes(4)) == RQ_BENCH_E_HANDLE, "write to a stream")
  var buf = [UInt8](repeating: 0, count: 4)
  var n = -1
  let rr = buf.withUnsafeMutableBufferPointer { rq_bench_read(w, $0.baseAddress, $0.count, &n) }
  try check(rr == RQ_BENCH_E_HANDLE, "read from a sink")
  try check(rq_bench_close(stream) == RQ_BENCH_OK, "close stream")
  // Arguments that the write refuses, as the read does; nothing is copied.
  try check(rq_bench_write(w, nil, 0) == RQ_BENCH_E_NULL, "null buffer, len 0")
  try check(rq_bench_write(w, nil, 4) == RQ_BENCH_E_NULL, "null buffer")
  try check(write(w, docBytes(8), len: 0) == RQ_BENCH_E_ARG, "len 0")
  try check(write(w, docBytes(5)) == RQ_BENCH_E_ARG, "len over the chunk")
  var copied: UInt64 = 99
  try check(rq_bench_copied(w, &copied) == RQ_BENCH_OK && copied == 0, "no copy when refused")
  try check(write(w, docBytes(4)) == RQ_BENCH_OK, "write 1")
  try check(write(w, docBytes(1, from: 4)) == RQ_BENCH_E_ARG, "buffer of the sink full")
  try check(rq_bench_sink_check(w) == RQ_BENCH_OK, "check 1")
  try check(write(w, docBytes(4, from: 4)) == RQ_BENCH_OK, "write 2")
  try check(finish(w).0 == RQ_BENCH_E_ARG, "finish before the end")
  try check(rq_bench_sink_check(w) == RQ_BENCH_OK, "check 2")
  try check(write(w, docBytes(3, from: 8)) == RQ_BENCH_E_ARG, "over the end")
  try check(write(w, docBytes(2, from: 8)) == RQ_BENCH_OK, "short last write")
  try check(rq_bench_sink_check(w) == RQ_BENCH_OK, "check 3")
  try check(finish(w, cap: 31).0 == RQ_BENCH_E_ARG, "digest buffer of 31 bytes")
  let (fc, digest) = finish(w)
  try check(fc == RQ_BENCH_OK && digest == cDocSha256(size: 10), "sink digest")
  try check(rq_bench_copied(w, &copied) == RQ_BENCH_OK && copied == 10, "copied 10")
  try check(rq_bench_close(w) == RQ_BENCH_OK, "close sink")
  try check(rq_bench_close(w) == RQ_BENCH_E_HANDLE, "close sink twice")
  try check(write(w, docBytes(4)) == RQ_BENCH_E_HANDLE, "write after close")
  // A wrong byte: the check fails, and so does every later call (fail closed).
  let bad = rq_bench_open_sink(8, 4)
  try check(write(bad, [0, 0, 0, 0]) == RQ_BENCH_OK, "write wrong bytes")
  try check(rq_bench_sink_check(bad) == RQ_BENCH_E_DATA, "wrong byte")
  try check(write(bad, docBytes(4, from: 4)) == RQ_BENCH_E_DATA, "write after a wrong byte")
  try check(finish(bad).0 == RQ_BENCH_E_DATA, "finish after a wrong byte")
  try check(rq_bench_close(bad) == RQ_BENCH_OK, "close bad sink")
  // UniFFI sink: `&[u8]` is `Data` in the generated Swift.
  let us = openSink(size: 10, chunk: 4)
  try check(!us.writeChunk(bytes: Data()), "uniffi 0 bytes")
  try check(!us.writeChunk(bytes: Data(docBytes(5))), "uniffi over the chunk")
  try check(us.writeChunk(bytes: Data(docBytes(4))), "uniffi write")
  try check(us.check() && us.finish() == nil, "uniffi not complete")
  try check(us.copiedBytes() == 4, "uniffi copied")
  // A slice of a Data starts at its own first byte (withUnsafeBytes of the slice).
  let whole = Data([0, 0, 0, 0] + docBytes(4, from: 4))
  try check(us.writeChunk(bytes: whole[4..<8]) && us.check(), "uniffi Data slice")
  try check(!openSink(size: 10, chunk: 0).writeChunk(bytes: Data([7])), "uniffi bad open")
}

func parse(_ argv: [String]) throws -> [String: String] {
  var m: [String: String] = [:]
  var i = 0
  while i < argv.count {
    let k = argv[i]
    guard k.hasPrefix("--") else { throw BenchFailure(description: "unexpected \(k)") }
    if k == "--selfcheck" {
      m["selfcheck"] = "1"
      i += 1
      continue
    }
    guard i + 1 < argv.count else { throw BenchFailure(description: "\(k) needs a value") }
    m[String(k.dropFirst(2))] = argv[i + 1]
    i += 2
  }
  return m
}

/// The path of an output file: on iOS a relative name is in the Documents folder of the app.
func outputPath(_ name: String) -> String {
  #if os(iOS)
    if !name.hasPrefix("/"),
      let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
    {
      return docs.appendingPathComponent(name).path
    }
  #endif
  return name
}

/// Writes the status file (when --status is set), prints `line` and exits with `code`.
func finish(_ status: String?, _ code: Int32, _ line: String) -> Never {
  if let status {
    do {
      try "\(line)\n".write(toFile: outputPath(status), atomically: true, encoding: .utf8)
    } catch {
      FileHandle.standardError.write(Data("FAIL: status file: \(error)\n".utf8))
      exit(1)
    }
  }
  if code == 0 {
    print(line)
  } else {
    FileHandle.standardError.write(Data("\(line)\n".utf8))
  }
  exit(code)
}

let options: [String: String]
do {
  options = try parse(Array(CommandLine.arguments.dropFirst()))
} catch {
  finish(nil, 2, "usage: \(error)")
}
let status = options["status"]

func usage(_ message: String) -> Never {
  finish(status, 2, "usage: \(message)")
}

do {
  if options["selfcheck"] != nil {
    try selfCheck()
    finish(status, 0, "ok")
  } else {
    guard let path = options["path"].flatMap(SwiftPath.init(rawValue:)) else { usage("--path") }
    guard let direction = Direction(rawValue: options["direction"] ?? "read") else {
      usage("--direction")
    }
    guard let size = options["size"].flatMap(UInt64.init) else { usage("--size") }
    guard let chunk = options["chunk"].flatMap(UInt32.init) else { usage("--chunk") }
    guard let out = options["out"] else { usage("--out") }
    let warmup = options["warmup"].flatMap(Int.init) ?? 200
    let docs = options["docs"].flatMap(Int.init) ?? 1000
    let r = try SwiftBench(path: path, direction: direction, size: size, chunk: chunk)
      .run(warmup: warmup, docs: docs)
    try r.json.write(toFile: outputPath(out), atomically: true, encoding: .utf8)
    print("\(r.path) \(r.direction) chunk \(r.chunk): median \(r.medianNs) ns, p95 \(r.p95Ns) ns")
    finish(status, 0, "ok")
  }
} catch {
  finish(status, 1, "FAIL: \(error)")
}
