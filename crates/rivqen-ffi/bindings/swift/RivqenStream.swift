// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

/// Import rivqen_stream.h in the bridging header. The SDK supplies the
/// address from this engine's streamRegistry() and serializes access.
struct RivqenStream {
  private let engine: AnyObject
  private let registry: OpaquePointer
  private let handle: UInt64

  init?(engine: AnyObject, registryAddress: UInt64, handle: UInt64) {
    guard let address = UInt(exactly: registryAddress),
      let pointer = OpaquePointer(bitPattern: address)
    else { return nil }
    self.engine = engine
    self.registry = pointer
    self.handle = handle
  }

  /// The value is a count on OK and a catalog number on FAILED.
  typealias Reply = (status: Int32, value: Int)

  func read(into buffer: UnsafeMutableRawBufferPointer) -> Reply {
    withExtendedLifetime(engine) {
      var count = 0
      let status = rq_stream_read(
        registry, handle, buffer.bindMemory(to: UInt8.self).baseAddress,
        buffer.count, &count)
      return (status, count)
    }
  }

  func write(_ buffer: UnsafeRawBufferPointer) -> Reply {
    withExtendedLifetime(engine) {
      var count = 0
      let status = rq_stream_write(
        registry, handle, buffer.bindMemory(to: UInt8.self).baseAddress,
        buffer.count, &count)
      return (status, count)
    }
  }

  func available() -> Reply {
    withExtendedLifetime(engine) {
      var count = 0
      let status = rq_stream_available(registry, handle, &count)
      return (status, count)
    }
  }

  func close() -> Int32 {
    withExtendedLifetime(engine) { rq_stream_close(registry, handle) }
  }
}
