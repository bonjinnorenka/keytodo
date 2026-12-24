import Foundation
import Observation
import UIKit

/// 一覧画面の状態。active/archiveの両方を保持し、表示中の方だけを絞り込む。
/// 画面の状態を更新するため、メインアクターで動かす。
@MainActor
@Observable
final class TaskListViewModel {
    private let repository: any TaskRepository
    /// 「今日」「期限切れ」の判定に使うタイムゾーン(接続設定の値)。
    let timeZone: TimeZone

    private(set) var tasks: [TodoTask.Status: [TodoTask]] = [:]
    private(set) var loaded: Set<TodoTask.Status> = []
    private(set) var errors: [TodoTask.Status: RepositoryError] = [:]
    private(set) var loading: Set<TodoTask.Status> = []
    /// 書き込みのたびに増やす。一覧取得のレース検出に使う。
    private var generation = 0

    var selectedTab: TodoTask.Status = .active
    var category: String?
    var selectedTags: [String] = []

    /// トースト表示用。一時的なメッセージと任意のアクション。
    struct Toast: Equatable {
        var text: String
        var actionTitle: String?
    }
    var toast: Toast?

    init(repository: any TaskRepository, timeZone: TimeZone = .current) {
        self.repository = repository
        self.timeZone = timeZone
    }

    // MARK: - 読み込み

    /// 画面表示・フォアグラウンド復帰・引き下げで呼ぶ。
    func reload() async {
        await load(.active)
        if selectedTab == .archive { await load(.archive) }
    }

    func load(_ status: TodoTask.Status) async {
        guard !loading.contains(status) else { return }
        loading.insert(status)
        defer { loading.remove(status) }
        while true {
            // 取得中に書き込みが入ると、古い一覧で追加や完了が画面上で巻き戻る。
            // 開始時の世代と変わっていたら結果を捨てて取り直す。
            let generationAtStart = generation
            do {
                let fetched = try await repository.list(TaskFilter(status: status))
                if generation == generationAtStart {
                    tasks[status] = fetched
                    loaded.insert(status)
                    errors[status] = nil
                    return
                }
            } catch let error as RepositoryError {
                errors[status] = error
                return
            } catch {
                errors[status] = .transport
                return
            }
        }
    }

    // MARK: - 絞り込み

    /// 現在のタブの全タスク(絞り込み前)。
    var baseTasks: [TodoTask] {
        tasks[selectedTab] ?? []
    }

    /// カテゴリ・タグ(AND)で絞り込んだ一覧。
    var visibleTasks: [TodoTask] {
        baseTasks.filter { task in
            if let category, task.category != category { return false }
            return selectedTags.allSatisfy { task.tags.contains($0) }
        }
    }

    /// 絞り込み解除。
    func clearFilters() {
        category = nil
        selectedTags = []
    }

    /// 現在のタブに存在するカテゴリ(件数順)。
    var availableCategories: [String] {
        var counts: [String: Int] = [:]
        for task in baseTasks {
            if let category = task.category { counts[category, default: 0] += 1 }
        }
        return counts.keys.sorted { counts[$0]! == counts[$1]! ? $0 < $1 : counts[$0]! > counts[$1]! }
    }

    /// 現在のタブに存在するタグと、絞り込み後の件数。
    var availableTags: [(name: String, count: Int)] {
        var all: Set<String> = []
        for task in baseTasks { all.formUnion(task.tags) }
        var hit: [String: Int] = [:]
        for task in visibleTasks {
            for tag in task.tags { hit[tag, default: 0] += 1 }
        }
        return all.map { ($0, hit[$0] ?? 0) }
            .sorted { $0.count == $1.count ? $0.name < $1.name : $0.count > $1.count }
    }

    var hasActiveFilters: Bool { category != nil || !selectedTags.isEmpty }

    /// 説明文の取得(編集シート用)。
    func detail(id: TodoTask.ID) async throws -> TodoTaskDetail {
        try await repository.detail(id: id)
    }

    /// フォームのタグ候補。active/archive両方のタスクから集める。
    var knownTags: [String] {
        var counts: [String: Int] = [:]
        for task in tasks.values.flatMap({ $0 }) {
            for tag in task.tags { counts[tag, default: 0] += 1 }
        }
        return counts.keys.sorted { counts[$0]! == counts[$1]! ? $0 < $1 : counts[$0]! > counts[$1]! }
    }

    /// フォームのカテゴリ候補。
    var knownCategories: [String] {
        var counts: [String: Int] = [:]
        for task in tasks.values.flatMap({ $0 }) {
            if let category = task.category { counts[category, default: 0] += 1 }
        }
        return counts.keys.sorted { counts[$0]! == counts[$1]! ? $0 < $1 : counts[$0]! > counts[$1]! }
    }

    // MARK: - 書き込み

    /// 完了/未完了の切り替え。楽観的に反映し、失敗時は戻す。成功時は取り消しトーストを出す。
    func toggleCompletion(_ task: TodoTask) async {
        let completing = !task.isCompleted
        applyOptimistic(taskID: task.id, status: completing ? .archive : .active)
        do {
            let updated = try await inBackground {
                completing
                    ? try await self.repository.complete(id: task.id)
                    : try await self.repository.reopen(id: task.id)
            }
            place(updated)
            showToast(completing ? "完了にしました" : "未完了に戻しました",
                      actionTitle: "取り消す") { [weak self] in
                await self?.toggleCompletion(updated)
            }
        } catch {
            // 失敗したら元に戻す。
            applyOptimistic(taskID: task.id, status: task.status)
            showToast(message(for: error))
        }
    }

    func create(_ draft: TaskDraft) async throws -> TodoTask {
        let task = try await inBackground { try await self.repository.create(draft) }
        place(task)
        await load(task.status)
        return task
    }

    func update(id: TodoTask.ID, _ patch: TaskPatch) async throws -> TodoTask {
        let task = try await inBackground { try await self.repository.update(id: id, patch) }
        place(task)
        await load(task.status)
        return task
    }

    func delete(_ task: TodoTask) async throws {
        _ = try await inBackground { try await self.repository.delete(id: task.id) }
        removeLocal(task.id)
        showToast("削除しました")
    }

    // MARK: - ローカル反映

    /// coreと同じ並び(期限昇順、期限なし末尾)でローカル配列に差し込む。
    private func place(_ task: TodoTask) {
        generation += 1
        removeLocalSilently(task.id)
        tasks[task.status, default: []].append(task)
        tasks[task.status]?.sort(by: Self.taskOrder)
    }

    private func removeLocal(_ id: TodoTask.ID) {
        generation += 1
        removeLocalSilently(id)
    }

    private func removeLocalSilently(_ id: TodoTask.ID) {
        for status in TodoTask.Status.allCases {
            tasks[status]?.removeAll { $0.id == id }
        }
    }

    private func applyOptimistic(taskID id: TodoTask.ID, status: TodoTask.Status) {
        guard var task = tasks.values.flatMap({ $0 }).first(where: { $0.id == id }) else { return }
        task.status = status
        place(task)
    }

    private static func taskOrder(_ a: TodoTask, _ b: TodoTask) -> Bool {
        switch (a.due, b.due) {
        case let (x?, y?): return x == y ? a.id < b.id : x < y
        case (_?, nil): return true
        case (nil, _?): return false
        case (nil, nil): return a.id < b.id
        }
    }

    // MARK: - その他

    /// 書き込み中にアプリが背景に回っても完了まで実行する。
    private func inBackground<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) async throws -> T {
        let assertion = await MainActor.run {
            UIApplication.shared.beginBackgroundTask(withName: "keytodo-write")
        }
        defer {
            if assertion != .invalid {
                Task { @MainActor in UIApplication.shared.endBackgroundTask(assertion) }
            }
        }
        return try await work()
    }

    func showToast(_ text: String, actionTitle: String? = nil,
                   action: (@Sendable () async -> Void)? = nil) {
        toast = Toast(text: text, actionTitle: actionTitle)
        toastAction = action
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(7))
            guard let self, self.toast?.text == text else { return }
            self.dismissToast()
        }
    }

    /// トーストのボタンに紐づく処理。
    var toastAction: (@Sendable () async -> Void)?

    func dismissToast() {
        toast = nil
        toastAction = nil
    }

    func runToastAction() {
        let action = toastAction
        dismissToast()
        guard let action else { return }
        Task { await action() }
    }

    func message(for error: any Error) -> String {
        (error as? RepositoryError)?.message
            ?? "通信に失敗しました。もう一度試してください。"
    }
}

