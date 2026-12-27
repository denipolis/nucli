import Foundation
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
            configuration.preferredAssetRepresentationMode = .compatible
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
                let types = ["public.jpeg", "public.png", "public.image"]
                guard let type = types.first(where: provider.hasItemConformingToTypeIdentifier) else { continue }
                group.enter()
                provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in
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
