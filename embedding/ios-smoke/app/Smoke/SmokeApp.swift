// Runs the Guion smoke test once at launch, prints the JSON report between markers on standard
// output (read by `xcrun simctl launch --console-pty` and `xcrun devicectl ... --console`) and
// shows it. Launched with `--exit`, the app quits after printing.
import SwiftUI

func runSmoke() -> String {
    let bundle = Bundle.main.resourcePath ?? ""
    let work = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].path
    guard let pointer = guion_smoke_run(bundle, work) else {
        return "{\"error\":\"no report\"}"
    }
    let report = String(cString: pointer)
    guion_smoke_free(pointer)
    return report
}

@main
struct SmokeApp: App {
    @State private var report = "running…"

    var body: some Scene {
        WindowGroup {
            ScrollView {
                Text(report)
                    .font(.system(.footnote, design: .monospaced))
                    .padding()
            }
            .task {
                let result = await Task.detached(priority: .userInitiated) { runSmoke() }.value
                print("GUION_SMOKE_BEGIN")
                print(result)
                print("GUION_SMOKE_END")
                fflush(stdout)
                report = result
                if CommandLine.arguments.contains("--exit") {
                    exit(0)
                }
            }
        }
    }
}
