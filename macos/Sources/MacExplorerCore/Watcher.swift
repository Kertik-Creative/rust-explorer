import CoreServices
import Foundation

/// FSEvents-based live directory watcher with 120ms debounce.
public final class DirWatcher {
    private var stream: FSEventStreamRef?
    private let queue = DispatchQueue(label: "mac.explorer.fsevents")
    private var debounceWork: DispatchWorkItem?
    private let onChanged: () -> Void

    public init(url: URL, onChanged: @escaping () -> Void) {
        self.onChanged = onChanged
        start(url: url)
    }

    private func start(url: URL) {
        let pathsToWatch = [url.path] as CFArray
        var ctx = FSEventStreamContext(
            version: 0,
            info: Unmanaged.passUnretained(self).toOpaque(),
            retain: nil,
            release: nil,
            copyDescription: nil
        )
        let flags = FSEventStreamCreateFlags(
            kFSEventStreamCreateFlagUseCFTypes |
            kFSEventStreamCreateFlagNoDefer |
            kFSEventStreamCreateFlagFileEvents
        )
        guard let stream = FSEventStreamCreate(
            nil,
            { _, info, _, _, _, _ in
                guard let info = info else { return }
                let watcher = Unmanaged<DirWatcher>.fromOpaque(info).takeUnretainedValue()
                watcher.scheduleNotify()
            },
            &ctx,
            pathsToWatch,
            FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
            0.12,
            flags
        ) else {
            return
        }
        self.stream = stream
        FSEventStreamSetDispatchQueue(stream, queue)
        FSEventStreamStart(stream)
    }

    private func scheduleNotify() {
        debounceWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            DispatchQueue.main.async {
                self?.onChanged()
            }
        }
        debounceWork = work
        queue.asyncAfter(deadline: .now() + .milliseconds(120), execute: work)
    }

    public func stop() {
        debounceWork?.cancel()
        debounceWork = nil
        if let s = stream {
            FSEventStreamStop(s)
            FSEventStreamInvalidate(s)
            FSEventStreamRelease(s)
            stream = nil
        }
    }

    deinit {
        stop()
    }
}
