import Foundation
import AVKit
import PhotosUI
import UIKit

@objc
public final class NucliPhotoPicker: NSObject, PHPickerViewControllerDelegate {
    private var handler: (([String]) -> Void)?

    @objc
    public static func pick(_ handler: @escaping ([String]) -> Void) {
        DispatchQueue.main.async {
            guard let root = Self.rootViewController() else {
                handler([])
                return
            }
            var configuration = PHPickerConfiguration()
            configuration.filter = .images
            configuration.selectionLimit = 0
            let picker = PHPickerViewController(configuration: configuration)
            let delegate = NucliPhotoPicker()
            delegate.handler = handler
            picker.delegate = delegate
            objc_setAssociatedObject(picker, &NucliPhotoPicker.key, delegate, .OBJC_ASSOCIATION_RETAIN)
            root.present(picker, animated: true)
        }
    }

    private static func rootViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController
            ?? scenes.flatMap(\.windows).first?.rootViewController
    }

    private static var key: UInt8 = 0

    public func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true) {
            let handler = self.handler
            self.handler = nil
            guard let handler = handler else { return }
            guard !results.isEmpty else {
                handler([])
                return
            }
            let group = DispatchGroup()
            let lock = NSLock()
            var paths: [String] = []
            for result in results {
                let provider = result.itemProvider
                guard provider.hasItemConformingToTypeIdentifier("public.image") else { continue }
                group.enter()
                provider.loadFileRepresentation(forTypeIdentifier: "public.image") { url, _ in
                    if let url = url {
                        let suffix = url.pathExtension.isEmpty ? "jpg" : url.pathExtension
                        let copy = URL(fileURLWithPath: NSTemporaryDirectory())
                            .appendingPathComponent(UUID().uuidString)
                            .appendingPathExtension(suffix)
                        try? FileManager.default.copyItem(at: url, to: copy)
                        lock.lock()
                        paths.append(copy.path)
                        lock.unlock()
                    }
                    group.leave()
                }
            }
            group.notify(queue: .main) { handler(paths) }
        }
    }
}

@_cdecl("nucli_pick_photos")
public func nucli_pick_photos(_ handler: @escaping @convention(block) ([String]) -> Void) {
    NucliPhotoPicker.pick(handler)
}
private final class NucliVideoPlayer: UIViewController {
    private let localFile: URL
    private let playback = AVPlayerViewController()

    init(url: URL) {
        localFile = url
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        return nil
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Video"
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            systemItem: .done,
            primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) }
        )
        playback.player = AVPlayer(url: localFile)
        playback.player?.isMuted = true
        playback.allowsPictureInPicturePlayback = false
        addChild(playback)
        view.addSubview(playback.view)
        playback.view.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            playback.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            playback.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            playback.view.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            playback.view.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor)
        ])
        playback.didMove(toParent: self)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        playback.player?.play()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed || navigationController?.isBeingDismissed == true {
            playback.player?.pause()
            playback.player = nil
            try? FileManager.default.removeItem(at: localFile)
        }
    }
}

@_cdecl("nucli_play_video")
public func nucli_play_video(_ path: NSString) -> Bool {
    let url = URL(fileURLWithPath: path as String)
    return MainActor.assumeIsolated {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard let root = scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController,
              root.presentedViewController == nil else {
            try? FileManager.default.removeItem(at: url)
            return false
        }
        let controller = UINavigationController(rootViewController: NucliVideoPlayer(url: url))
        controller.modalPresentationStyle = .pageSheet
        root.present(controller, animated: true)
        return true
    }
}
