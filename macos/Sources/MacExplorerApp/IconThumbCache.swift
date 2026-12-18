import AppKit
import QuickLookThumbnailing

final class IconThumbCache {
    static let shared = IconThumbCache()

    private let iconCache = NSCache<NSString, NSImage>()
    private let thumbCache = NSCache<NSString, NSImage>()
    private var inFlight = Set<String>()
    private let lock = NSLock()

    private init() {
        iconCache.countLimit = 1024
        thumbCache.countLimit = 512
    }

    func icon(for url: URL, isDir: Bool, size: CGFloat) -> NSImage {
        let ext = url.pathExtension.lowercased()
        let keyPart = (isDir || ext == "app") ? "PATH:\(url.path)" : "EXT:\(ext)"
        let key = "\(keyPart)|\(Int(size))" as NSString
        if let cached = iconCache.object(forKey: key) {
            return cached
        }
        let img = NSWorkspace.shared.icon(forFile: url.path)
        img.size = NSSize(width: size, height: size)
        iconCache.setObject(img, forKey: key)
        return img
    }

    func thumbnail(for url: URL, isDir: Bool, size: CGFloat, onReady: @escaping () -> Void) -> NSImage {
        let bucket: Int
        if size <= 20 { bucket = 16 }
        else if size <= 38 { bucket = 32 }
        else if size <= 64 { bucket = 48 }
        else if size <= 128 { bucket = 96 }
        else { bucket = 256 }

        if isDir || bucket <= 32 {
            return icon(for: url, isDir: isDir, size: size)
        }

        let keyStr = "\(url.path)|\(bucket)"
        let key = keyStr as NSString
        if let cached = thumbCache.object(forKey: key) {
            return cached
        }

        lock.lock()
        let alreadyLoading = inFlight.contains(keyStr)
        if !alreadyLoading {
            inFlight.insert(keyStr)
        }
        lock.unlock()

        if !alreadyLoading {
            let reqSize = CGSize(width: CGFloat(bucket), height: CGFloat(bucket))
            let req = QLThumbnailGenerator.Request(
                fileAt: url,
                size: reqSize,
                scale: NSScreen.main?.backingScaleFactor ?? 2.0,
                representationTypes: .thumbnail
            )
            QLThumbnailGenerator.shared.generateBestRepresentation(for: req) { [weak self] rep, _ in
                guard let self = self else { return }
                self.lock.lock()
                self.inFlight.remove(keyStr)
                self.lock.unlock()
                if let rep = rep {
                    let img = rep.nsImage
                    self.thumbCache.setObject(img, forKey: key)
                    DispatchQueue.main.async {
                        onReady()
                    }
                }
            }
        }

        return icon(for: url, isDir: isDir, size: size)
    }

    func clearThumbnails() {
        thumbCache.removeAllObjects()
    }
}
