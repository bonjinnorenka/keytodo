import Foundation

/// プレビュー・テスト用のインメモリ実装。coreと同じ並び順(期限昇順、期限なしは末尾)を再現する。
final class InMemoryTaskRepository: TaskRepository, @unchecked Sendable {
    private var tasks: [String: TodoTask] = [:]
    private var descriptions: [String: String] = [:]
    private var counter: UInt64 = 0

    init(seed: [TodoTask] = []) {
        for task in seed {
            tasks[task.id] = task
            descriptions[task.id] = ""
        }
    }

    func list(_ filter: TaskFilter) async throws -> [TodoTask] {
        tasks.values
            .filter { $0.status == filter.status }
            .filter { task in
                if let category = filter.category, task.category != category { return false }
                return filter.tags.allSatisfy { task.tags.contains($0) }
            }
            .sorted(by: Self.order)
    }

    func detail(id: TodoTask.ID) async throws -> TodoTaskDetail {
        guard let task = tasks[id] else { throw RepositoryError.notFound }
        return TodoTaskDetail(task: task, description: descriptions[id] ?? "")
    }

    func create(_ draft: TaskDraft) async throws -> TodoTask {
        counter += 1
        let task = TodoTask(
            id: String(format: "01J%019d", counter),
            name: draft.name,
            status: .active,
            due: draft.due,
            category: draft.category,
            tags: draft.tags,
            updatedAt: nil
        )
        tasks[task.id] = task
        descriptions[task.id] = draft.description
        return task
    }

    func update(id: TodoTask.ID, _ patch: TaskPatch) async throws -> TodoTask {
        guard var task = tasks[id] else { throw RepositoryError.notFound }
        if case .clear = patch.name {
            throw RepositoryError.validation("name cannot be empty")
        }
        if case let .set(value) = patch.name { task.name = value }
        if case let .set(value) = patch.due { task.due = value }
        if case .clear = patch.due { task.due = nil }
        if case let .set(value) = patch.category { task.category = value.isEmpty ? nil : value }
        if case .clear = patch.category { task.category = nil }
        if case let .set(value) = patch.tags { task.tags = value }
        if case let .set(value) = patch.description { descriptions[id] = value }
        if case .clear = patch.description { descriptions[id] = "" }
        task.updatedAt = Date()
        tasks[id] = task
        return task
    }

    func complete(id: TodoTask.ID) async throws -> TodoTask {
        try await setStatus(id, .archive)
    }

    func reopen(id: TodoTask.ID) async throws -> TodoTask {
        try await setStatus(id, .active)
    }

    func delete(id: TodoTask.ID) async throws -> Bool {
        descriptions[id] = nil
        return tasks.removeValue(forKey: id) != nil
    }

    private func setStatus(_ id: TodoTask.ID, _ status: TodoTask.Status) async throws -> TodoTask {
        guard var task = tasks[id] else { throw RepositoryError.notFound }
        task.status = status
        task.updatedAt = Date()
        tasks[id] = task
        return task
    }

    /// coreの `tasks.sort_by_key(|t| (t.due.is_none(), t.due, t.id))` と同じ順序。
    private static func order(_ a: TodoTask, _ b: TodoTask) -> Bool {
        switch (a.due, b.due) {
        case let (x?, y?): return x == y ? a.id < b.id : x < y
        case (_?, nil): return true
        case (nil, _?): return false
        case (nil, nil): return a.id < b.id
        }
    }
}
