import AppKit
import OpenBoardCore
import SwiftUI

struct OpenBoardApp: App {
    @NSApplicationDelegateAdaptor private var appDelegate: AppDelegate
    @ViewState private var launch = Launch.start()
    @ViewState private var setupModel: AppModel?

    var body: some Scene {
        Window("OpenBoard", id: "main") {
            Group {
                if let model = setupModel {
                    ContentView(model: model)
                        .runsTestTools(model: model)
                } else {
                    switch launch {
                    case .ready(let model):
                        ContentView(model: model)
                            .runsTestTools(model: model)
                    case .needsSetup(let message):
                        RepositoryBootstrapView(reason: message) { model in
                            setupModel = model
                        }
                    }
                }
            }
            .modifier(Themed())
            .defaultAppStorage(Launch.defaults)
        }
        .defaultSize(width: 1280, height: 800)
        .windowStyle(.hiddenTitleBar)
        .restorationBehavior(.disabled)
        .commands {
            AppCommands(model: setupModel ?? launch.model)
        }

        Settings {
            SettingsView(model: setupModel ?? launch.model) { model in
                setupModel = model
            }
                .modifier(Themed())
                .defaultAppStorage(Launch.defaults)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        DockIcon.follow(Launch.defaults)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        Launch.current?.shutdown()
    }
}

enum Launch {
    case ready(AppModel)
    case needsSetup(String)

    var model: AppModel? {
        guard case .ready(let model) = self else { return nil }
        return model
    }

    private static let testRepo: String? = ProcessInfo.processInfo.environment["APP_REPO"]
    @MainActor static var current: AppModel?
    @MainActor static var lastFailure: String?

    /// Test runs (a repository in /tmp) get their own, freshly cleared settings, so they never touch the user's.
    static let defaults: UserDefaults = {
        let defaults: UserDefaults
        if let testRepo, isTemporary(testRepo) {
            let suite = "com.igorsyrbu.openboard.test"
            defaults = UserDefaults(suiteName: suite) ?? .standard
            defaults.removePersistentDomain(forName: suite)
            // `APP_SET=cardStyle=solid,workLayout=list` starts a test run with other settings.
            for pair in (ProcessInfo.processInfo.environment["APP_SET"] ?? "").split(separator: ",") {
                let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
                if parts.count == 2 { defaults.set(parts[1], forKey: parts[0]) }
            }
        } else {
            defaults = .standard
        }
        SettingKey.registerDefaults(in: defaults)
        return defaults
    }()

    @MainActor static func start() -> Launch {
        let environment = ProcessInfo.processInfo.environment
        let path = testRepo ?? configuredRepoPath()
        do {
            let store = try ProjectStore.open(path: path)
            if environment["APP_SEED"] == "1" {
                guard let testRepo, isTemporary(testRepo) else {
                    return .needsSetup("Sample data is only written to a repository in /tmp (set APP_REPO).")
                }
                try TestTools.seed(store)
            }
            let model = AppModel(store: store, storePath: path, defaults: defaults)
            if testRepo == nil {
                Backups.runIfDue(model: model)
            }
            current = model
            return .ready(model)
        } catch {
            return .needsSetup(error.userMessage)
        }
    }

    static var suggestedRepoPath: String {
        FileManager.default.homeDirectoryForCurrentUser
            .appending(path: "OpenBoard", directoryHint: .isDirectory)
            .path(percentEncoded: false)
    }

    static func configuredRepoPath() -> String {
        if let stored = defaults.string(forKey: SettingKey.repoPath), !stored.isEmpty { return stored }
        let suggested = suggestedRepoPath
        defaults.set(suggested, forKey: SettingKey.repoPath)
        return suggested
    }

    /// Started on a repository in /tmp: tests, seed data, and snapshots.
    static var isTest: Bool { testRepo.map(isTemporary) ?? false }

    static func isTemporary(_ path: String) -> Bool {
        path.hasPrefix("/tmp/") || path.hasPrefix("/private/tmp/")
    }
}
