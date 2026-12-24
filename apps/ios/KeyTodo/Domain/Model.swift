import Foundation

/// core側のMAX_NAME_BYTESに合わせる。
let maxNameBytes = 100

/// タスク名のUTF-8バイト数。
func nameByteCount(_ name: String) -> Int {
    name.utf8.count
}

/// 一覧・詳細で使うタスク。`Task` という名前はSwift Concurrencyと衝突するため `TodoTask`。
struct TodoTask: Identifiable, Hashable, Sendable {
    enum Status: String, Sendable, Hashable, CaseIterable {
        case active
        case archive
    }

    let id: String
    var name: String
    var status: Status
    /// 期限の瞬間(絶対時刻)。表示・グループ化は設定のタイムゾーンで行う。
    var due: Date?
    var category: String?
    var tags: [String]
    var updatedAt: Date?

    var isCompleted: Bool { status == .archive }
}

struct TodoTaskDetail: Sendable {
    var task: TodoTask
    var description: String
}

/// 一覧の絞り込み。カテゴリは完全一致、タグはすべて含む(AND)。
struct TaskFilter: Sendable, Hashable {
    var status: TodoTask.Status
    var category: String? = nil
    /// すべて含むタグ。
    var tags: [String] = []

    var isEmpty: Bool { category == nil && tags.isEmpty }
}

/// フィールドの三態変更。`Keep` は変更なし、`Clear` は未設定に戻す。
/// 生成バインディングの `FieldChange` と衝突しないよう `FieldUpdate` とする。
enum FieldUpdate<Value: Sendable & Hashable>: Sendable, Hashable {
    case keep
    case clear
    case set(Value)

    /// `.set` の値。keep/clearはnil。
    var value: Value? {
        if case let .set(value) = self { return value }
        return nil
    }
}

/// 追加フォームの入力。
struct TaskDraft: Sendable {
    var name: String
    /// 期限の瞬間。nilは期限なし。
    var due: Date? = nil
    var category: String? = nil
    var tags: [String] = []
    var description: String = ""
}

/// 更新パッチ。変更するフィールドだけを `.set` / `.clear` にする。
struct TaskPatch: Sendable {
    var name: FieldUpdate<String> = .keep
    var due: FieldUpdate<Date> = .keep
    var category: FieldUpdate<String> = .keep
    var tags: FieldUpdate<[String]> = .keep
    var description: FieldUpdate<String> = .keep

    var isEmpty: Bool {
        if case .keep = name, case .keep = due, case .keep = category,
           case .keep = tags, case .keep = description {
            return true
        }
        return false
    }
}

/// リポジトリのエラー分類。coreのErrorに対応する。
enum RepositoryError: Error, Sendable, Equatable {
    /// 入力を直せばよい。
    case validation(String)
    /// 接続設定の問題。
    case config(String)
    /// タスクが見つからない。一覧を再読み込みする。
    case notFound
    /// 書き込みは成功したが後片付けが残っている。CoreTaskRepositoryが同じ操作を再実行する。
    case partial
    /// 通信エラー。適用されたか不明。createは自動再試行しない(重複する)。
    case transport
    /// ストレージのHTTPエラー。statusのみ保持し、code/messageは保持しない。
    case storage(status: Int)
    /// ストレージの応答または保存データを解釈できない。
    case invalidResponse
    /// 接続設定が未保存。
    case notConfigured

    /// ユーザーに見せる日本語メッセージ。
    var message: String {
        switch self {
        case .validation(let message): "入力を確認してください。\(message)"
        case .config(let message): "接続設定を確認してください。\(message)"
        case .notFound: "タスクが見つかりません。ほかの端末で削除された可能性があります。"
        case .partial: "保存しましたが、古いデータの削除が残っています。"
        // 書き込みは適用されたか不明なことがある。安易な再試行は重複(特に作成)に
        // つながるため、まず一覧の更新を促す。
        case .transport: "通信に失敗しました。反映されたか不明な場合があるので、先に一覧を更新して確認してください。"
        case .storage(let status): "ストレージでエラーが発生しました(HTTP \(status))。"
        case .invalidResponse: "ストレージの応答を解釈できませんでした。"
        case .notConfigured: "接続設定をしてください。"
        }
    }

    /// 一覧の取得に失敗したときのメッセージ。読み取りは再試行しても重複しないため、
    /// 書き込み向けの「先に一覧を更新」ではなく再試行を促す。
    var listMessage: String {
        self == .transport ? "通信に失敗しました。もう一度試してください。" : message
    }
}
