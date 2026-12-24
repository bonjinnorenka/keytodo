import SwiftUI

@main
struct KeyTodoApp: App {
    @State private var appModel = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(appModel)
        }
    }
}

/// 接続設定があれば一覧、なければ初期設定画面。
struct RootView: View {
    @Environment(AppModel.self) private var appModel

    var body: some View {
        Group {
            if let repository = appModel.repository {
                // 設定が変わるとViewModelごと作り直し、古い接続先を使い続けないようにする。
                TaskListView(repository: repository, timeZone: appModel.timeZone)
                    .id(appModel.settings)
            } else {
                NavigationStack {
                    SettingsView(isFirstRun: true)
                }
            }
        }
        .tint(AppColors.selected)
    }
}
