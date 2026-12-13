import Foundation
import Virtualization

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data("nestlet-vz-helper: \(message)\n".utf8))
    exit(code)
}

func warn(_ message: String) {
    FileHandle.standardError.write(Data("nestlet-vz-helper: \(message)\n".utf8))
}

/// Connect to the runtime's Unix control socket. The descriptor carries the control
/// stream in both directions, unchanged.
func connectControl(_ path: String) -> FileHandle {
    var address = sockaddr_un()
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    let bytes = Array(path.utf8)
    guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
        fail("control socket path is too long: \(path)")
    }
    withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
    let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
    guard descriptor >= 0 else {
        fail("cannot create a socket: \(String(cString: strerror(errno)))")
    }
    let connected = withUnsafePointer(to: &address) { pointer in
        pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
    }
    guard connected == 0 else {
        fail("cannot connect to control socket \(path): \(String(cString: strerror(errno)))")
    }
    return FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
}

/// Write all of `bytes` to `descriptor`; false when the peer is gone.
private func writeAll(_ descriptor: Int32, _ bytes: UnsafeRawBufferPointer) -> Bool {
    var offset = 0
    while offset < bytes.count {
        let written = write(descriptor, bytes.baseAddress! + offset, bytes.count - offset)
        if written < 0 {
            if errno == EINTR { continue }
            return false
        }
        offset += written
    }
    return true
}

/// Copy bytes from `source` to `destination` until either side ends, then half-close the
/// destination so the peer sees the end of the stream.
private func pump(from source: Int32, to destination: Int32) {
    var buffer = [UInt8](repeating: 0, count: 64 * 1024)
    while true {
        let count = buffer.withUnsafeMutableBytes { read(source, $0.baseAddress, $0.count) }
        if count < 0 && errno == EINTR { continue }
        if count <= 0 { break }
        let sent = buffer.withUnsafeBytes {
            writeAll(destination, UnsafeRawBufferPointer(rebasing: $0[0..<count]))
        }
        if !sent { break }
    }
    shutdown(destination, SHUT_WR)
}

/// Passes the guest agent's virtio socket stream to the runtime's control socket, byte for
/// byte in both directions. The control socket is connected before the machine starts, so
/// the guest agent never depends on the order of the two ends. One guest connection is
/// bridged per run: the control stream is a single session, and a second guest connection
/// is refused.
final class ControlBridge: NSObject, VZVirtioSocketListenerDelegate {
    private let control: FileHandle
    private var connection: VZVirtioSocketConnection?

    init(control: FileHandle) {
        self.control = control
    }

    func listener(
        _ listener: VZVirtioSocketListener,
        shouldAcceptNewConnection connection: VZVirtioSocketConnection,
        from socketDevice: VZVirtioSocketDevice
    ) -> Bool {
        guard self.connection == nil else {
            warn("refusing a second guest control connection")
            return false
        }
        self.connection = connection  // keeps the descriptor open
        let guest = connection.fileDescriptor
        let host = control.fileDescriptor
        DispatchQueue.global().async { pump(from: guest, to: host) }
        DispatchQueue.global().async { pump(from: host, to: guest) }
        return true
    }
}
