import Foundation

/// タスクの読み書き。画面はこのprotocolだけに依存し、coreの生成型は実装の中に閉じ込める。
protocol TaskRepository: Sendable {
    /// filter.status の一覧を返す。説明文は含まない。
    func list(_ filter: TaskFilter) async throws -> [TodoTask]
    func detail(id: TodoTask.ID) async throws -> TodoTaskDetail
    func create(_ draft: TaskDraft) async throws -> TodoTask
    func update(id: TodoTask.ID, _ patch: TaskPatch) async throws -> TodoTask
    func complete(id: TodoTask.ID) async throws -> TodoTask
    func reopen(id: TodoTask.ID) async throws -> TodoTask
    /// 戻り値は対象が存在したか。
    func delete(id: TodoTask.ID) async throws -> Bool
}

extension TodoTask {
    /// ULID文字列をIDとして使う。
    typealias ID = String
}
