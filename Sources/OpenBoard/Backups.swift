import Foundation

/// Daily JSON exports next to the data file, so a bad import or a slip of the mouse can be undone.
enum Backups {
    static let kept = 14

    /// JSON exports kept with the app's machine-local state, never inside the git repository.
    static func folder(for storePath: String) -> URL {
        _ = storePath
        return URL.applicationSupportDirectory
            .appending(path: "OpenBoard", directoryHint: .isDirectory)
            .appending(path: "Backups", directoryHint: .isDirectory)
    }

    static func lastBackup(in defaults: UserDefaults) -> Date? {
        let seconds = defaults.double(forKey: SettingKey.lastBackupAt)
        return seconds > 0 ? Date(timeIntervalSince1970: seconds) : nil
    }

    static func runIfDue(model: AppModel) {
        guard model.defaults.bool(forKey: SettingKey.automaticBackups) else { return }
        if let last = lastBackup(in: model.defaults), Date.now.timeIntervalSince(last) < 24 * 60 * 60 { return }
        backUp(model: model)
    }

    @discardableResult
    static func backUp(model: AppModel) -> Bool {
        guard let json = model.exportJSON() else { return false }
        let folder = folder(for: model.storePath)
        let stamp = Date.now.formatted(.iso8601.year().month().day().time(includingFractionalSeconds: false))
            .replacingOccurrences(of: ":", with: "-")
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try json.write(to: folder.appending(path: "OpenBoard \(stamp).json"), atomically: true, encoding: .utf8)
            model.defaults.set(Date.now.timeIntervalSince1970, forKey: SettingKey.lastBackupAt)
            prune(folder)
            return true
        } catch {
            model.errorMessage = "Backup failed: \(error.localizedDescription)"
            return false
        }
    }

    private static func prune(_ folder: URL) {
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        let backups = files.filter { $0.pathExtension == "json" }.sorted { $0.lastPathComponent > $1.lastPathComponent }
        for old in backups.dropFirst(kept) {
            try? FileManager.default.removeItem(at: old)
        }
    }
}
