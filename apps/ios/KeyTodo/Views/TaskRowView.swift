import SwiftUI

/// 一覧の1行。左に完了チェック、右にタスク名とメタ情報。
struct TaskRowView: View {
    let task: TodoTask
    let timeZone: TimeZone
    let group: DueGrouper.GroupKey
    let onToggle: () -> Void
    let onSelect: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            Button(action: onToggle) {
                ZStack {
                    Circle()
                        .strokeBorder(AppColors.ink, lineWidth: 2.5)
                        .background(
                            task.isCompleted
                                ? AppColors.selected
                                : Color.clear,
                            in: Circle()
                        )
                    if task.isCompleted {
                        Image(systemName: "checkmark")
                            .font(.system(size: 12, weight: .black))
                            .foregroundStyle(AppColors.onSelected)
                    }
                }
                .frame(width: 26, height: 26)
                .frame(width: 44, height: 56)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(task.isCompleted ? "\(task.name)を未完了に戻す" : "\(task.name)を完了にする")

            Button(action: onSelect) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(task.name)
                        .font(.body.weight(task.isCompleted ? .medium : .bold))
                        .foregroundStyle(task.isCompleted ? AppColors.sub : AppColors.ink)
                        .multilineTextAlignment(.leading)
                    metaLine
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 13)
                .padding(.leading, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }

    @ViewBuilder
    private var metaLine: some View {
        let parts = metaParts
        if !parts.isEmpty {
            HStack(spacing: 12) {
                ForEach(parts.indices, id: \.self) { index in
                    let part = parts[index]
                    Text(part.text)
                        .font(.footnote)
                        .foregroundStyle(part.isLate ? AppColors.red : AppColors.sub)
                        .fontWeight(part.isLate || part.isDue ? .bold : .regular)
                }
            }
        }
    }

    private var metaParts: [(text: String, isDue: Bool, isLate: Bool)] {
        var parts: [(String, Bool, Bool)] = []
        if let dueText = dueText, let due = task.due {
            let isLate = group == .overdue
            parts.append((dueText, true, isLate))
        }
        if let category = task.category, !category.isEmpty {
            parts.append((category, false, false))
        }
        for tag in task.tags {
            parts.append(("#\(tag)", false, false))
        }
        return parts
    }

    /// グループに応じた期限表示。今日/明日は時刻のみ、それ以外は日付+時刻。
    private var dueText: String? {
        guard let due = task.due else { return nil }
        let isEndOfDay = CalendarDate.isEndOfDay(due, in: timeZone)
        switch group {
        case .today, .tomorrow:
            return isEndOfDay ? nil : timeString(due)
        default:
            var text = CalendarDate.title(due, in: timeZone)
            if !isEndOfDay { text += " " + timeString(due) }
            return text
        }
    }

    private func timeString(_ date: Date) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.hour, .minute], from: date)
        return String(format: "%02d:%02d", comps.hour ?? 0, comps.minute ?? 0)
    }
}
