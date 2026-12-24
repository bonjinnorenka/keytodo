import Foundation

/// keytodo-core(生成バインディング)を `TaskRepository` に適合させる実装。
/// 生成された型はこのファイルの中に閉じ込める。
final class CoreTaskRepository: TaskRepository, @unchecked Sendable {
    private let client: KeyTodoClient
    private let settings: StorageSettings

    init(settings: StorageSettings) throws {
        self.settings = settings
        do {
            self.client = try KeyTodoClient(settings: Self.ffiSettings(settings))
        } catch let error as KeyTodoError {
            throw Self.repositoryError(error)
        }
    }

    // MARK: - TaskRepository

    func list(_ filter: TaskFilter) async throws -> [TodoTask] {
        let result = try await mapErrors {
            try await self.client.list(status: Self.ffiStatus(filter.status))
        }
        return result.tasks
            .map(Self.todoTask)
            .filter { task in
                if let category = filter.category, task.category != category { return false }
                return filter.tags.allSatisfy { task.tags.contains($0) }
            }
    }

    func detail(id: TodoTask.ID) async throws -> TodoTaskDetail {
        let detail = try await mapErrors { try await self.client.detail(id: id) }
        return TodoTaskDetail(
            task: Self.todoTask(detail.task),
            description: detail.description
        )
    }

    func create(_ draft: TaskDraft) async throws -> TodoTask {
        let input = NewTaskInput(
            name: draft.name,
            due: draft.due.map(dueInputString),
            category: draft.category.flatMap { $0.isEmpty ? nil : $0 },
            tags: draft.tags,
            description: draft.description
        )
        // Transportエラー時は適用されたか不明で重複し得るため、自動再試行しない。
        // Partialも再試行すると同じタスクが重複し得るため、エラー変換のみで再実行はしない。
        return Self.todoTask(try await mapErrors { try await self.client.create(draft: input) })
    }

    func update(id: TodoTask.ID, _ patch: TaskPatch) async throws -> TodoTask {
        if case .clear = patch.name {
            throw RepositoryError.validation("name cannot be empty")
        }
        let tags: [String]?
        switch patch.tags {
        case .keep: tags = nil
        case .clear: tags = []
        case let .set(value): tags = value
        }
        let ffiPatch = TaskPatchInput(
            name: patch.name.value,
            due: Self.ffiFieldChange(patch.due) { self.dueInputString($0) },
            category: Self.ffiFieldChange(patch.category) { $0 },
            tags: tags,
            description: Self.ffiFieldChange(patch.description) { $0 }
        )
        return Self.todoTask(try await withPartialRetry {
            try await self.client.update(id: id, patch: ffiPatch)
        })
    }

    func complete(id: TodoTask.ID) async throws -> TodoTask {
        Self.todoTask(try await withPartialRetry { try await self.client.complete(id: id) })
    }

    func reopen(id: TodoTask.ID) async throws -> TodoTask {
        Self.todoTask(try await withPartialRetry { try await self.client.reopen(id: id) })
    }

    func delete(id: TodoTask.ID) async throws -> Bool {
        try await withPartialRetry { try await self.client.delete(id: id) }
    }

    // MARK: - 変換

    private static func ffiSettings(_ s: StorageSettings) -> ConnectionSettings {
        ConnectionSettings(
            endpoint: s.endpoint,
            region: s.region,
            bucket: s.bucket,
            accessKeyId: s.accessKeyId,
            secretAccessKey: s.secretAccessKey,
            sessionToken: s.sessionToken,
            rootPrefix: s.rootPrefix,
            addressingStyle: s.addressingStyle == .path ? .path : .virtualHosted,
            copyMode: Self.ffiCopyMode(s.copyMode),
            timeZone: s.timeZone
        )
    }

    private static func ffiStatus(_ status: TodoTask.Status) -> TaskStatus {
        status == .active ? .active : .archive
    }

    private static func ffiCopyMode(_ mode: StorageSettings.CopyMode) -> CopyModeSetting {
        switch mode {
        case .auto: return .auto
        case .native: return .native
        case .getPut: return .getPut
        }
    }

    private static func todoTask(_ info: TaskInfo) -> TodoTask {
        TodoTask(
            id: info.id,
            name: info.name,
            status: info.status == .active ? .active : .archive,
            due: info.due.flatMap(parseISO8601),
            category: info.category,
            tags: info.tags,
            updatedAt: info.updatedAt.flatMap(parseISO8601)
        )
    }

    /// RFC 3339(オフセット付き)にする。オフセットなしで渡すとcore側のタイムゾーン解釈に
    /// 依存し、アプリとcoreで食い違うとずれて保存されるため。
    private func dueInputString(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = settings.timeZoneObject
        formatter.dateFormat = "yyyy-MM-dd'T'HH:mm:ssXXXXX"
        return formatter.string(from: date)
    }

    private static func ffiFieldChange<Value>(
        _ change: FieldUpdate<Value>,
        transform: (Value) -> String
    ) -> FieldChange {
        switch change {
        case .keep: return .keep
        case .clear: return .clear
        case let .set(value): return .set(value: transform(value))
        }
    }

    /// KeyTodoErrorをRepositoryErrorに写す。それ以外はTransport扱い。
    private func mapErrors<T: Sendable>(
        _ operation: @Sendable () async throws -> T
    ) async throws -> T {
        do {
            return try await operation()
        } catch let error as KeyTodoError {
            throw Self.repositoryError(error)
        } catch {
            throw RepositoryError.transport
        }
    }

    /// `Partial` は書き込み成功・後片付け残り。同じ操作を再実行して復旧する。
    /// 冪等な操作(update/complete/reopen/delete)にのみ使うこと。
    private func withPartialRetry<T: Sendable>(
        _ operation: @Sendable () async throws -> T
    ) async throws -> T {
        var attempt = 0
        while true {
            do {
                return try await operation()
            } catch let error as KeyTodoError {
                attempt += 1
                if error == .Partial, attempt < 3 { continue }
                throw Self.repositoryError(error)
            } catch {
                throw RepositoryError.transport
            }
        }
    }

    static func repositoryError(_ error: KeyTodoError) -> RepositoryError {
        switch error {
        case let .Validation(message): .validation(message)
        case let .Config(message): .config(message)
        case .NotFound: .notFound
        case .Partial: .partial
        case .Transport: .transport
        case let .Storage(status): .storage(status: Int(status))
        case .InvalidResponse: .invalidResponse
        }
    }
}

/// ISO 8601(UTC)文字列をDateに。小数秒の有無両方を受け付ける。
func parseISO8601(_ string: String) -> Date? {
    if let date = ISO8601DateFormatter.withFractional.date(from: string) { return date }
    return ISO8601DateFormatter.plain.date(from: string)
}

private extension ISO8601DateFormatter {
    static let withFractional: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter
    }()

    static let plain: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter
    }()
}
