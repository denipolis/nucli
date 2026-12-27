import AVKit
import QuickLook
import UIKit
import UniformTypeIdentifiers

private let part: Int64 = 1048576
private var filmKey: UInt8 = 0

private func free() -> UIViewController? {
    let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
    let root = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController
    return root?.presentedViewController == nil ? root : nil
}

private final class NucliFilm: NSObject, AVAssetResourceLoaderDelegate {
    static weak var current: NucliFilm?

    let id: UInt64
    private let size: Int64
    private let type: String
    private let ask: (Int64, Int64) -> Void
    private let ended: (NSString?) -> Void
    private var waiting: [AVAssetResourceLoadingRequest] = []
    private var watching: NSKeyValueObservation?
    private var reason: String?
    private weak var screen: UIViewController?

    init(id: UInt64, type: String, size: Int64, ask: @escaping (Int64, Int64) -> Void, ended: @escaping (NSString?) -> Void) {
        self.id = id
        self.type = type
        self.size = size
        self.ask = ask
        self.ended = ended
    }

    deinit {
        ended(reason as NSString?)
    }

    func watch(_ item: AVPlayerItem, on screen: UIViewController) {
        self.screen = screen
        watching = item.observe(\.status) { [weak self] item, _ in
            guard item.status == .failed else { return }
            DispatchQueue.main.async { self?.stop("iOS cannot play this video. The file is damaged or of an unknown kind.") }
        }
    }

    func stop(_ reason: String) {
        if self.reason == nil { self.reason = reason }
        waiting.forEach { $0.finishLoading(with: URLError(.cannotLoadFromNetwork)) }
        waiting.removeAll()
        screen?.dismiss(animated: true)
    }

    func arrived(_ data: Data, from: Int64) {
        for request in waiting {
            guard let wanted = request.dataRequest, wanted.currentOffset == from else { continue }
            wanted.respond(with: data.prefix(Int(min(Int64(data.count), end(of: wanted) - from))))
            next(request)
        }
    }

    private func end(of wanted: AVAssetResourceLoadingDataRequest) -> Int64 {
        wanted.requestsAllDataToEndOfResource ? size : min(size, wanted.requestedOffset + Int64(wanted.requestedLength))
    }

    private func next(_ request: AVAssetResourceLoadingRequest) {
        guard let wanted = request.dataRequest, wanted.currentOffset < end(of: wanted) else {
            waiting.removeAll { $0 === request }
            request.finishLoading()
            return
        }
        ask(wanted.currentOffset, min(part, end(of: wanted) - wanted.currentOffset))
    }

    func resourceLoader(
        _ loader: AVAssetResourceLoader,
        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest
    ) -> Bool {
        if let info = request.contentInformationRequest {
            info.contentType = type
            info.contentLength = size
            info.isByteRangeAccessSupported = true
        }
        waiting.append(request)
        next(request)
        return true
    }

    func resourceLoader(_ loader: AVAssetResourceLoader, didCancel request: AVAssetResourceLoadingRequest) {
        waiting.removeAll { $0 === request }
    }
}

@_cdecl("nucli_play_film")
public func nucli_play_film(
    _ id: UInt64,
    _ name: NSString,
    _ size: Int64,
    _ ask: @escaping @convention(block) (Int64, Int64) -> Void,
    _ ended: @escaping @convention(block) (NSString?) -> Void
) -> Bool {
    MainActor.assumeIsolated {
        let ending = name.pathExtension.lowercased()
        guard let root = free(), let url = URL(string: "nucli-film://\(id)/film.\(ending)") else { return false }
        let type = UTType(filenameExtension: ending)?.identifier ?? UTType.mpeg4Movie.identifier
        let film = NucliFilm(id: id, type: type, size: size, ask: ask, ended: ended)
        let asset = AVURLAsset(url: url)
        asset.resourceLoader.setDelegate(film, queue: .main)
        let item = AVPlayerItem(asset: asset)
        let screen = AVPlayerViewController()
        screen.player = AVPlayer(playerItem: item)
        screen.allowsPictureInPicturePlayback = false
        objc_setAssociatedObject(screen, &filmKey, film, .OBJC_ASSOCIATION_RETAIN)
        film.watch(item, on: screen)
        NucliFilm.current = film
        root.present(screen, animated: true) { screen.player?.play() }
        return true
    }
}

@_cdecl("nucli_film_part")
public func nucli_film_part(_ id: UInt64, _ from: Int64, _ bytes: UnsafePointer<UInt8>, _ count: Int) {
    let data = Data(bytes: bytes, count: count)
    MainActor.assumeIsolated {
        if let film = NucliFilm.current, film.id == id { film.arrived(data, from: from) }
    }
}

@_cdecl("nucli_film_stop")
public func nucli_film_stop(_ id: UInt64, _ reason: NSString) {
    MainActor.assumeIsolated {
        if let film = NucliFilm.current, film.id == id { film.stop(reason as String) }
    }
}

private final class NucliFile: NSObject, QLPreviewControllerDataSource {
    private let url: URL

    init(url: URL) {
        self.url = url
    }

    func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }

    func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
        url as NSURL
    }
}

@_cdecl("nucli_show_file")
public func nucli_show_file(_ path: NSString) -> Bool {
    let url = URL(fileURLWithPath: path as String)
    return MainActor.assumeIsolated {
        guard let root = free(), QLPreviewController.canPreview(url as NSURL) else { return false }
        let file = NucliFile(url: url)
        let screen = QLPreviewController()
        screen.dataSource = file
        objc_setAssociatedObject(screen, &filmKey, file, .OBJC_ASSOCIATION_RETAIN)
        root.present(screen, animated: true)
        return true
    }
}
