import SwiftUI

/// タスクの追加・編集シート。HTMLモックのフォーム構成をSwiftUIで再現。
struct TaskEditSheet: View {
    enum Route: Identifiable {
        /// 新規追加。絞り込み中のタグ・カテゴリを初期値として引き継ぐ。
        case new(initialTags: [String] = [], initialCategory: String? = nil)
        case edit(TodoTask)

        var id: String {
            switch self {
            case .new: "new"
            case let .edit(task): "edit-\(task.id)"
            }
        }
    }

    let route: Route
    let viewModel: TaskListViewModel
    let timeZone: TimeZone

    @Environment(\.dismiss) private var dismiss

    @State private var name = ""
    @State private var hasDue = true
    @State private var dueDate = Date()
    @State private var hasTime = false
    @State private var dueTime = Date()
    @State private var selectedTags: [String] = []
    @State private var newTag = ""
    @State private var category = ""
    @State private var description = ""
    @State private var descriptionState: DescriptionState = .loading
    @State private var errorMessage: String?
    @State private var isSaving = false
    @State private var confirmDelete = false
    /// 編集対象の説明文(変更検知用)。
    @State private var originalDescription: String?

    /// 編集対象。newの場合はnil。
    private var editingTask: TodoTask? {
        if case let .edit(task) = route { return task }
        return nil
    }

    /// 新規追加時の初期タグ。
    private var initialTags: [String] {
        if case let .new(tags, _) = route { return tags }
        return []
    }

    /// 新規追加時の初期カテゴリ。
    private var initialCategory: String? {
        if case let .new(_, category) = route { return category }
        return nil
    }

    private enum DescriptionState {
        case loading
        case loaded
        case failed
    }

    var body: some View {
        NavigationStack {
            Form {
                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .foregroundStyle(AppColors.red)
                            .fontWeight(.semibold)
                    }
                }

                Section("タスク名") {
                    TextField("タスク名", text: $name)
                        .font(.title3.weight(.bold))
                    byteCounter
                }

                Section("期限") {
                    duePresets
                    DatePicker("日付", selection: $dueDate, displayedComponents: .date)
                        .disabled(!hasDue)
                    Toggle("時刻を指定", isOn: $hasTime)
                        .disabled(!hasDue)
                    if hasDue && hasTime {
                        DatePicker("時刻", selection: $dueTime, displayedComponents: .hourAndMinute)
                    }
                }

                Section("タグ") {
                    tagPool
                    HStack {
                        TextField("新しいタグ", text: $newTag)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .onSubmit(addTag)
                        Button("付ける", action: addTag)
                    }
                }

                Section("カテゴリ") {
                    categoryPool
                    TextField("未設定", text: $category)
                        .autocorrectionDisabled()
                }

                Section("説明") {
                    descriptionEditor
                }

                if editingTask != nil {
                    Section {
                        Button(confirmDelete ? "元に戻せません。本当に削除する" : "タスクを削除",
                               role: .destructive) {
                            if confirmDelete {
                                Task { await deleteTask() }
                            } else {
                                confirmDelete = true
                            }
                        }
                        .disabled(isSaving)
                    }
                }
            }
            .navigationTitle(editingTask == nil ? "タスクを追加" : "タスクを編集")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("閉じる") { dismiss() }
                        // 保存中に閉じると失敗に気づかず入力も失われるため無効化する。
                        .disabled(isSaving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(isSaving ? "保存中" : (editingTask == nil ? "追加" : "保存")) {
                        Task { await save() }
                    }
                    .disabled(isSaving)
                }
            }
            .interactiveDismissDisabled(isSaving)
        }
        // DatePickerは環境のタイムゾーンで表示する。接続設定のタイムゾーンに合わせる。
        .environment(\.timeZone, timeZone)
        .presentationDetents([.large])
        .task { await loadInitial() }
    }

    // MARK: - タスク名

    @ViewBuilder
    private var byteCounter: some View {
        let count = nameByteCount(name.trimmingCharacters(in: .whitespacesAndNewlines))
        if count > Int(Double(maxNameBytes) * 0.7) {
            Text("\(count) / \(maxNameBytes)バイト")
                .font(.footnote)
                .foregroundStyle(count > maxNameBytes ? AppColors.red : AppColors.sub)
        }
    }

    // MARK: - 期限

    private var duePresets: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                presetButton("今日", days: 0)
                presetButton("明日", days: 1)
                presetButton("1週間後", days: 7)
                presetButton("なし", days: nil)
            }
        }
    }

    private func presetButton(_ label: String, days: Int?) -> some View {
        let selected: Bool = {
            guard let days else { return !hasDue }
            return hasDue && CalendarDate.isSameDay(dueDate, Date().addingTimeInterval(Double(days) * 86400), in: timeZone)
        }()
        return Button {
            if let days {
                hasDue = true
                dueDate = startOfDay(adding: days)
                hasTime = false
            } else {
                hasDue = false
            }
        } label: {
            Text(label)
                .font(.subheadline.weight(.semibold))
                .padding(.horizontal, 14)
                .frame(minHeight: 36)
                .background(selected ? AppColors.selected : AppColors.soft, in: Capsule())
                .foregroundStyle(selected ? AppColors.onSelected : AppColors.ink)
        }
        .buttonStyle(.plain)
    }

    // MARK: - タグ

    @ViewBuilder
    private var tagPool: some View {
        let pool = Array(Set(viewModel.knownTags + selectedTags)).sorted()
        if !pool.isEmpty {
            FlowLayout(spacing: 8) {
                ForEach(pool, id: \.self) { tag in
                    let on = selectedTags.contains(tag)
                    Button {
                        if on { selectedTags.removeAll { $0 == tag } }
                        else { selectedTags.append(tag) }
                    } label: {
                        Text(tag)
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, 12)
                            .frame(minHeight: 34)
                            .background(on ? AppColors.selected : AppColors.soft, in: Capsule())
                            .foregroundStyle(on ? AppColors.onSelected : AppColors.ink)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder
    private var categoryPool: some View {
        let pool = viewModel.knownCategories
        if !pool.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(pool, id: \.self) { cat in
                        let on = category == cat
                        Button {
                            category = on ? "" : cat
                        } label: {
                            Text(cat)
                                .font(.subheadline.weight(.semibold))
                                .padding(.horizontal, 12)
                                .frame(minHeight: 34)
                                .background(on ? AppColors.selected : AppColors.soft, in: Capsule())
                                .foregroundStyle(on ? AppColors.onSelected : AppColors.ink)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private func addTag() {
        let tag = newTag.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "#＃"))
        if !tag.isEmpty && !selectedTags.contains(tag) {
            selectedTags.append(tag)
        }
        newTag = ""
    }

    // MARK: - 説明

    @ViewBuilder
    private var descriptionEditor: some View {
        switch descriptionState {
        case .loading:
            HStack {
                ProgressView()
                Text("読み込み中")
                    .foregroundStyle(AppColors.sub)
            }
        case .failed:
            Text("読み込めませんでした。説明は変更されません")
                .foregroundStyle(AppColors.sub)
            TextEditor(text: $description)
                .frame(minHeight: 100)
                .disabled(true)
        case .loaded:
            TextEditor(text: $description)
                .frame(minHeight: 120)
        }
    }

    // MARK: - 初期化

    private func loadInitial() async {
        if let task = editingTask {
            name = task.name
            selectedTags = task.tags
            category = task.category ?? ""
            if let due = task.due {
                loadDue(due)
            } else {
                hasDue = false
            }
            // 説明は非同期で取得。一覧のtaskには含まれない。
            do {
                let detail = try await viewModel.detail(id: task.id)
                description = detail.description
                originalDescription = detail.description
                descriptionState = .loaded
            } catch {
                descriptionState = .failed
            }
        } else {
            // 新規: 期限の既定は今日。絞り込み中ならタグとカテゴリも引き継ぐ。
            dueDate = startOfDay(adding: 0)
            hasDue = true
            hasTime = false
            selectedTags = initialTags
            category = initialCategory ?? ""
            descriptionState = .loaded
        }
    }

    private func loadDue(_ due: Date) {
        hasDue = true
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: due)
        dueDate = calendar.date(from: DateComponents(year: comps.year, month: comps.month, day: comps.day)) ?? due
        dueTime = calendar.date(from: DateComponents(year: comps.year, month: comps.month, day: comps.day,
                                                      hour: comps.hour, minute: comps.minute)) ?? due
        hasTime = !(comps.hour == 23 && comps.minute == 59)
    }

    private func startOfDay(adding days: Int) -> Date {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let today = calendar.startOfDay(for: Date())
        return calendar.date(byAdding: .day, value: days, to: today) ?? today
    }

    /// フォームの状態から期限の瞬間を組み立てる。日付のみは23:59。
    private func composedDue() -> Date? {
        guard hasDue else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let day = calendar.dateComponents([.year, .month, .day], from: dueDate)
        let time = calendar.dateComponents([.hour, .minute], from: dueTime)
        let comps = DateComponents(year: day.year, month: day.month, day: day.day,
                                   hour: hasTime ? time.hour : 23,
                                   minute: hasTime ? time.minute : 59)
        return calendar.date(from: comps)
    }

    // MARK: - 保存・削除

    private func save() async {
        errorMessage = nil
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else {
            errorMessage = "タスク名を入力してください。"
            return
        }
        let bytes = nameByteCount(trimmedName)
        guard bytes <= maxNameBytes else {
            errorMessage = "タスク名は\(maxNameBytes)バイト(日本語で約33文字)までです。詳しい内容は説明に書いてください。"
            return
        }
        isSaving = true
        defer { isSaving = false }
        do {
            if let task = editingTask {
                let patch = buildPatch(for: task)
                if patch.isEmpty {
                    dismiss()
                    return
                }
                _ = try await viewModel.update(id: task.id, patch)
            } else {
                _ = try await viewModel.create(TaskDraft(
                    name: trimmedName,
                    due: composedDue(),
                    category: category.trimmingCharacters(in: .whitespaces).isEmpty ? nil : category.trimmingCharacters(in: .whitespaces),
                    tags: selectedTags,
                    description: description
                ))
            }
            dismiss()
        } catch {
            errorMessage = (error as? RepositoryError).map { viewModel.message(for: $0) }
                ?? "保存できませんでした。もう一度試してください。"
        }
    }

    /// 変更があったフィールドだけをパッチにする。
    private func buildPatch(for task: TodoTask) -> TaskPatch {
        var patch = TaskPatch()
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedName != task.name { patch.name = .set(trimmedName) }

        // 期限: フォームの値が初期値から変わっていなければ送らない。
        if dueFormChanged(for: task) {
            if let due = composedDue() {
                patch.due = .set(due)
            } else {
                patch.due = .clear
            }
        }

        let trimmedCategory = category.trimmingCharacters(in: .whitespaces)
        let originalCategory = task.category ?? ""
        if trimmedCategory != originalCategory {
            patch.category = trimmedCategory.isEmpty ? .clear : .set(trimmedCategory)
        }

        if !sameStrings(selectedTags, task.tags) {
            patch.tags = .set(selectedTags)
        }

        if descriptionState == .loaded, description != (originalDescription ?? "") {
            patch.description = .set(description)
        }
        return patch
    }

    /// 期限フォームが初期値から変わったか。
    private func dueFormChanged(for task: TodoTask) -> Bool {
        // newでは呼ばれない。editでは loadDue で設定した値と比較する。
        guard let originalDue = task.due else { return hasDue }
        guard hasDue else { return true }
        // フォーム上の「日付+時刻」が元のdueと同じ日・時刻を指すか。
        guard let composed = composedDue() else { return true }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let a = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: composed)
        let b = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: originalDue)
        return a != b
    }

    private func sameStrings(_ a: [String], _ b: [String]) -> Bool {
        a.count == b.count && zip(a, b).allSatisfy { $0 == $1 }
    }

    private func deleteTask() async {
        guard let task = editingTask else { return }
        isSaving = true
        defer { isSaving = false }
        do {
            try await viewModel.delete(task)
            dismiss()
        } catch {
            errorMessage = (error as? RepositoryError).map { viewModel.message(for: $0) }
                ?? "削除できませんでした。もう一度試してください。"
            confirmDelete = false
        }
    }
}
