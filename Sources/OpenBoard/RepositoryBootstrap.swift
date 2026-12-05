import AppKit
import OpenBoardCore
import SwiftUI

/// First run, or a repository that moved: create one, clone one, or open an existing folder.
/// Nothing is initialized implicitly; a folder without `.openboard.json` is reported, not adopted.
struct RepositoryBootstrapView: View {
    let reason: String?
    let onReady: (AppModel) -> Void

    @ViewState private var path = Launch.suggestedRepoPath
    @ViewState private var remote = ""
    @ViewState private var branch = ""
    @ViewState private var url = ""
    @ViewState private var error: String?
    @ViewState private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Welcome to OpenBoard")
                    .font(.largeTitle.weight(.semibold))
                Text("Projects live in a human-readable git repository. Create one here, clone one from a URL, or open an existing folder.")
                    .foregroundStyle(.secondary)
                if let reason {
                    Text(reason)
                        .font(.callout)
                        .foregroundStyle(.red)
                }
            }

            Form {
                Section("Repository") {
                    TextField("Folder", text: $path)
                }
                Section("Create a new repository") {
                    TextField("Remote (optional)", text: $remote)
                    TextField("Branch (optional)", text: $branch)
                    Button("Create Repository") { create() }
                        .disabled(busy || path.isEmpty)
                }
                Section("Clone a repository") {
                    TextField("URL", text: $url)
                    TextField("Branch (optional)", text: $branch)
                    Button("Clone Repository") { clone() }
                        .disabled(busy || path.isEmpty || url.isEmpty)
                }
                Section {
                    Button("Open Existing Folder…") { openFolder() }
                }
                if let error {
                    Section {
                        Text(error).foregroundStyle(.red)
                    }
                }
            }
            .formStyle(.grouped)
        }
        .padding(28)
        .frame(minWidth: 560, minHeight: 560)
    }

    private func create() {
        busy = true
        error = nil
        do {
            let store = try ProjectStore.create(
                path: path,
                remote: remote.isEmpty ? nil : remote,
                branch: branch.isEmpty ? nil : branch
            )
            adopt(store)
        } catch {
            self.error = error.userMessage
            busy = false
        }
    }

    private func clone() {
        busy = true
        error = nil
        do {
            let store = try ProjectStore.clone(
                path: path,
                url: url,
                branch: branch.isEmpty ? nil : branch
            )
            adopt(store)
        } catch {
            self.error = error.userMessage
            busy = false
        }
    }

    private func openFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Open"
        guard panel.runModal() == .OK, let folder = panel.url else { return }
        busy = true
        error = nil
        do {
            let store = try ProjectStore.open(path: folder.path(percentEncoded: false))
            path = folder.path(percentEncoded: false)
            adopt(store)
        } catch {
            self.error = error.userMessage
            busy = false
        }
    }

    private func adopt(_ store: ProjectStore) {
        // A repository switch replaces the live model: stop the old worker and let it commit/push
        // before the new one starts. First run has no previous model.
        if let previous = Launch.current {
            previous.shutdown()
        }
        Launch.defaults.set(path, forKey: SettingKey.repoPath)
        Launch.defaults.set(remote, forKey: SettingKey.repoRemote)
        Launch.defaults.set(branch, forKey: SettingKey.repoBranch)
        let model = AppModel(store: store, storePath: path, defaults: Launch.defaults)
        Launch.current = model
        busy = false
        onReady(model)
    }
}
