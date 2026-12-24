import Foundation

/// タイムゾーンを考慮した日付比較・整形。
enum CalendarDate {
    /// `date` の `timeZone` での日付(時刻成分を持たない比較用)。
    static func day(_ date: Date, in timeZone: TimeZone) -> DateComponents {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        return calendar.dateComponents([.year, .month, .day], from: date)
    }

    static func isSameDay(_ a: Date, _ b: Date, in timeZone: TimeZone) -> Bool {
        day(a, in: timeZone) == day(b, in: timeZone)
    }

    /// `timeZone` での日付に `days` を加える。
    static func addingDays(_ days: Int, to date: Date, in timeZone: TimeZone) -> DateComponents {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let day = calendar.startOfDay(for: date)
        return calendar.dateComponents([.year, .month, .day],
                                       from: calendar.date(byAdding: .day, value: days, to: day) ?? day)
    }
    /// 「M月d日（曜）」形式。年が違う場合は「Y年」を前置。
    static func title(_ date: Date, in timeZone: TimeZone, now: Date = Date()) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.year, .month, .day], from: date)
        let weekday = calendar.component(.weekday, from: date)
        let weekdayName = calendar.shortWeekdaySymbols[weekday - 1]
        let currentYear = calendar.component(.year, from: now)
        let yearPrefix = comps.year == currentYear ? "" : "\(comps.year ?? currentYear)年"
        return "\(yearPrefix)\(comps.month ?? 0)月\(comps.day ?? 0)日（\(weekdayName)）"
    }

    /// 一覧の期限表示。「M/d(曜) HH:mm」。23:59(=日付のみ)なら時刻を省く。
    static func dueLabel(_ due: Date, timeZone: TimeZone, includeYear: Bool = false) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: due)
        let weekday = calendar.component(.weekday, from: due)
        let weekdayName = calendar.shortWeekdaySymbols[weekday - 1]
        let yearPrefix = includeYear ? "\(comps.year ?? 0)/" : ""
        let datePart = "\(yearPrefix)\(comps.month ?? 0)/\(comps.day ?? 0)(\(weekdayName))"
        if comps.hour == 23 && comps.minute == 59 {
            return datePart
        }
        return String(format: "%@ %02d:%02d", datePart, comps.hour ?? 0, comps.minute ?? 0)
    }

    /// そのタイムゾーンでの時刻成分が23:59か(日付のみ入力の印)。
    static func isEndOfDay(_ date: Date, in timeZone: TimeZone) -> Bool {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.hour, .minute], from: date)
        return comps.hour == 23 && comps.minute == 59
    }
}

/// 一覧の期限グループ分け。HTMLモックと同じ区分。
enum DueGrouper {
    enum GroupKey: Hashable {
        case overdue
        case today
        case tomorrow
        case week
        case later
        case none
        /// 完了タブの単一グループ。
        case archive

        var title: String {
            switch self {
            case .overdue: "期限切れ"
            case .today: "今日"
            case .tomorrow: "明日"
            case .week: "7日以内"
            case .later: "それ以降"
            case .none: "期限なし"
            case .archive: "更新が新しい順"
            }
        }
    }

    struct Group: Identifiable {
        var key: GroupKey
        var tasks: [TodoTask]
        var id: GroupKey { key }
        var title: String { key.title }
    }

    /// アクティブタブ: 期限切れ/今日/明日/7日以内/それ以降/期限なし。
    /// 完了タブ: 更新が新しい順の1グループ。
    static func groups(for tasks: [TodoTask], tab: TodoTask.Status, timeZone: TimeZone) -> [Group] {
        if tab == .archive {
            let sorted = tasks.sorted {
                ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast)
            }
            return sorted.isEmpty ? [] : [Group(key: .archive, tasks: sorted)]
        }

        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let now = Date()
        // 期限切れ判定はHTMLと同じく約1分の猶予を持たせる。
        let overdueThreshold = now.addingTimeInterval(-60)
        let today = calendar.startOfDay(for: now)
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: today) ?? today
        let weekEnd = calendar.date(byAdding: .day, value: 7, to: today) ?? today

        var result: [GroupKey: [TodoTask]] = [:]
        var order: [GroupKey] = []
        for task in tasks {
            let key: GroupKey
            if let due = task.due {
                if due < overdueThreshold {
                    key = .overdue
                } else if due < tomorrow {
                    key = .today
                } else if due < weekEnd {
                    // 明日か7日以内かを分ける
                    key = due < calendar.date(byAdding: .day, value: 2, to: today) ?? tomorrow ? .tomorrow : .week
                } else {
                    key = .later
                }
            } else {
                key = .none
            }
            if result[key] == nil { order.append(key) }
            result[key, default: []].append(task)
        }
        return order.map { Group(key: $0, tasks: result[$0] ?? []) }
    }
}
