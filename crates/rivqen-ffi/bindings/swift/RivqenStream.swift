// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

/// Import rivqen_stream.h in the bridging header. The SDK serializes access.
struct RivqenStream {
  private let channel: FfiStreamChannel
  private let registry: OpaquePointer
  private let handle: UInt64

  init?(engine: FfiEngine, handle: UInt64) throws {
    let channel = try engine.streamChannel()
    let registryAddress = try channel.address()
    guard let address = UInt(exactly: registryAddress),
      let pointer = OpaquePointer(bitPattern: address)
    else { return nil }
    self.channel = channel
    self.registry = pointer
    self.handle = handle
  }

  /// The value is a count on OK and a catalog number on FAILED.
  typealias Reply = (status: Int32, value: Int)

  /// The writable buffer must contain no initialized values of a non-trivial type.
  /// Keep it outside the registry and all stream buffers. No other thread
  /// may use the buffer during the call.
  func read(into buffer: UnsafeMutableRawBufferPointer) -> Reply {
    withExtendedLifetime(channel) {
      var count = 0
      let status = buffer.withMemoryRebound(to: UInt8.self) { bytes in
        rq_stream_read(registry, handle, bytes.baseAddress, bytes.count, &count)
      }
      return (status, count)
    }
  }

  /// The readable buffer must contain initialized bytes.
  /// Keep it outside the registry and all stream buffers. No other thread
  /// may use the buffer during the call.
  func write(_ buffer: UnsafeRawBufferPointer) -> Reply {
    withExtendedLifetime(channel) {
      var count = 0
      let status = buffer.withMemoryRebound(to: UInt8.self) { bytes in
        rq_stream_write(registry, handle, bytes.baseAddress, bytes.count, &count)
      }
      return (status, count)
    }
  }

  func available() -> Reply {
    withExtendedLifetime(channel) {
      var count = 0
      let status = rq_stream_available(registry, handle, &count)
      return (status, count)
    }
  }

  func close() -> Int32 {
    withExtendedLifetime(channel) { rq_stream_close(registry, handle) }
  }
}
