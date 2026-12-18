import CoreServices
import Foundation

private final class WeakWatcherBox {
    weak var watcher: DirWatcher?

    init(_ watcher: DirWatcher) {
        self.watcher = watcher
    }
}

/// FSEvents-based live directory watcher with 120ms debounce.
public final class DirWatcher {
    private static let queueKey = DispatchSpecificKey<ObjectIdentifier>()

    private var stream: FSEventStreamRef?
    private let queue = DispatchQueue(label: "mac.explorer.fsevents")
    private var debounceWork: DispatchWorkItem?
    private let stoppedLock = NSLock()
    private var stopped = false
    private let onChanged: () -> Void

    public init(url: URL, onChanged: @escaping () -> Void) {
        self.onChanged = onChanged
        queue.setSpecific(key: Self.queueKey, value: ObjectIdentifier(self))
        start(url: url)
    }

    private var isStopped: Bool {
        stoppedLock.lock()
        let val = stopped
        stoppedLock.unlock()
        return val
    }

    private func onQueue(_ block: () -> Void) {
        if DispatchQueue.getSpecific(key: Self.queueKey) == ObjectIdentifier(self) {
            block()
        } else {
            queue.sync(execute: block)
        }
    }

    private func start(url: URL) {
        let pathsToWatch = [url.path] as CFArray
        let box = WeakWatcherBox(self)
        var ctx = FSEventStreamContext(
            version: 0,
            info: Unmanaged.passUnretained(box).toOpaque(),
            retain: { info in
                guard let info = info else { return nil }
                _ = Unmanaged<WeakWatcherBox>.fromOpaque(info).retain()
                return info
            },
            release: { info in
                guard let info = info else { return }
                Unmanaged<WeakWatcherBox>.fromOpaque(info).release()
            },
            copyDescription: nil
        )
        let flags = FSEventStreamCreateFlags(
            kFSEventStreamCreateFlagUseCFTypes |
            kFSEventStreamCreateFlagNoDefer |
            kFSEventStreamCreateFlagFileEvents
        )
        guard let createdStream = withExtendedLifetime(box, {
            FSEventStreamCreate(
                nil,
                { _, info, _, _, _, _ in
                    guard let info = info else { return }
                    let box = Unmanaged<WeakWatcherBox>.fromOpaque(info).takeUnretainedValue()
                    box.watcher?.scheduleNotify()
                },
                &ctx,
                pathsToWatch,
                FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
                0.12,
                flags
            )
        }) else {
            return
        }
        onQueue {
            guard !isStopped else {
                FSEventStreamRelease(createdStream)
                return
            }
            self.stream = createdStream
            FSEventStreamSetDispatchQueue(createdStream, queue)
            FSEventStreamStart(createdStream)
        }
    }

    private func scheduleNotify() {
        guard !isStopped else { return }
        debounceWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self = self, !self.isStopped else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self = self, !self.isStopped else { return }
                self.onChanged()
            }
        }
        debounceWork = work
        queue.asyncAfter(deadline: .now() + .milliseconds(120), execute: work)
    }

    public func stop() {
        stoppedLock.lock()
        stopped = true
        stoppedLock.unlock()

        onQueue {
            debounceWork?.cancel()
            debounceWork = nil
            if let s = stream {
                FSEventStreamStop(s)
                FSEventStreamInvalidate(s)
                FSEventStreamRelease(s)
                stream = nil
            }
        }
    }

    deinit {
        stop()
    }
}
