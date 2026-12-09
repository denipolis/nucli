import SwiftUI

@main
struct UplinkApp: App {
    var body: some Scene {
        WindowGroup {
            Text("Nucli Uplink is installed. Run scripts/mobile.sh device to install the real app.")
                .font(.system(.body, design: .monospaced))
                .padding()
        }
    }
}