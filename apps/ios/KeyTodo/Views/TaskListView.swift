import SwiftUI

/// 一覧画面。HTMLモックの構成(黄色いヘッダ、セグメント、タグチップ、期限グループ)をSwiftUIで再現。
struct TaskListView: View {
    @Environment(AppModel.self) private var appModel
    @Environment(\.scenePhase) private var scenePhase

    @State private var viewModel: TaskListViewModel
    @State private var sheet: TaskEditSheet.Route?
    @State private var showSettings = false
    @State private var showAllTags = false

    private let repository: any TaskRepository
    private let timeZone: TimeZone

    init(repository: any TaskRepository, timeZone: TimeZone) {
        self.repository = repository
        self.timeZone = timeZone
        _viewModel = State(initialValue: TaskListViewModel(repository: repository, timeZone: timeZone))
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            content
        }
        .background(AppColors.background)
        .overlay(alignment: .bottom) { dock }
        .sheet(item: $sheet) { route in
            TaskEditSheet(route: route, viewModel: viewModel, timeZone: timeZone)
        }
        .sheet(isPresented: $showSettings) {
            NavigationStack { SettingsView() }
        }
        .task { await viewModel.reload() }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { Task { await viewModel.reload() } }
        }
    }

    // MARK: - ヘッダ

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .bottom) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(todayTitle)
                        .font(.system(size: 30, weight: .black))
                    Text(summaryText)
                        .font(.subheadline.weight(.medium))
                        .opacity(0.85)
                }
                Spacer()
                Button {
                    showSettings = true
                } label: {
                    Image(systemName: "gearshape")
                        .font(.title3.weight(.bold))
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("接続設定")
                Button {
                    Task { await viewModel.reload() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.title3.weight(.bold))
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("一覧を更新")
            }

            Picker("表示するタスク", selection: Binding(
                get: { viewModel.selectedTab },
                set: { viewModel.selectedTab = $0 }
            )) {
                Text("未完了").tag(TodoTask.Status.active)
                Text("完了").tag(TodoTask.Status.archive)
            }
            .pickerStyle(.segmented)
            .onChange(of: viewModel.selectedTab) { _, tab in
                if !viewModel.loaded.contains(tab) {
                    Task { await viewModel.load(tab) }
                }
            }

            if !viewModel.availableCategories.isEmpty {
                Menu {
                    Button("全カテゴリ") { viewModel.category = nil }
                    ForEach(viewModel.availableCategories, id: \.self) { category in
                        Button(category) { viewModel.category = category }
                    }
                } label: {
                    HStack {
                        Text(viewModel.category ?? "全カテゴリ")
                            .lineLimit(1)
                        Spacer()
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.bold))
                    }
                    .font(.headline)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 44)
                    .background(AppColors.tag, in: RoundedRectangle(cornerRadius: 12))
                }
            }

            tagChips

            if viewModel.hasActiveFilters {
                HStack {
                    Text(conditionText)
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    Button("解除") { viewModel.clearFilters() }
                        .font(.subheadline.weight(.bold))
                        .underline()
                }
            }
        }
        .foregroundStyle(AppColors.onField)
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 12)
        .background(AppColors.field)
    }

    private var tagChips: some View {
        let tags = viewModel.availableTags
        let shown = showAllTags ? tags : Array(tags.prefix(10))
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(shown, id: \.name) { tag in
                    tagChip(name: tag.name, count: tag.count)
                }
                if tags.count > 10 {
                    Button(showAllTags ? "少なく表示" : "ほか\(tags.count - 10)個") {
                        showAllTags.toggle()
                    }
                    .font(.subheadline.weight(.semibold))
                    .padding(.horizontal, 8)
                }
            }
            .padding(.vertical, 2)
        }
    }

    private func tagChip(name: String, count: Int) -> some View {
        let selected = viewModel.selectedTags.contains(name)
        let disabled = count == 0 && !selected
        return Button {
            if selected {
                viewModel.selectedTags.removeAll { $0 == name }
            } else {
                viewModel.selectedTags.append(name)
            }
        } label: {
            HStack(spacing: 6) {
                Circle()
                    .fill(selected ? AppColors.onField : AppColors.field)
                    .frame(width: 10, height: 10)
                Text(name)
                Text("\(count)")
                    .opacity(0.7)
                    .font(.footnote)
            }
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 12)
            .frame(minHeight: 36)
            .background(selected ? AppColors.selected : AppColors.tag, in: Capsule())
            .foregroundStyle(selected ? AppColors.onSelected : AppColors.ink)
        }
        .disabled(disabled)
        .opacity(disabled ? 0.45 : 1)
    }

    // MARK: - 本文

    private var content: some View {
        let status = viewModel.selectedTab
        return VStack(spacing: 0) {
            // 表示中の一覧が最新でないことを知らせる。一覧が空のときはemptyStateで知らせる。
            if let error = viewModel.errors[status], !viewModel.baseTasks.isEmpty {
                loadErrorBanner(error, status: status)
            }
            if viewModel.loaded.contains(status) || viewModel.errors[status] != nil {
                if viewModel.visibleTasks.isEmpty {
                    emptyState
                } else {
                    taskList
                }
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func loadErrorBanner(_ error: RepositoryError, status: TodoTask.Status) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text("一覧を更新できません。表示は最新ではない可能性があります。")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(AppColors.red)
                Text(error.listMessage)
                    .font(.footnote)
                    .foregroundStyle(AppColors.sub)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button("もう一度試す") { Task { await viewModel.load(status) } }
                .font(.subheadline.weight(.bold))
                .disabled(viewModel.loading.contains(status))
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(AppColors.soft)
    }

    private var taskList: some View {
        let groups = DueGrouper.groups(for: viewModel.visibleTasks,
                                       tab: viewModel.selectedTab,
                                       timeZone: timeZone)
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 0, pinnedViews: []) {
                ForEach(groups, id: \.key) { group in
                    Section {
                        ForEach(group.tasks) { task in
                            TaskRowView(task: task,
                                        timeZone: timeZone,
                                        group: group.key,
                                        onToggle: { Task { await viewModel.toggleCompletion(task) } },
                                        onSelect: { sheet = .edit(task) })
                            Divider()
                        }
                    } header: {
                        HStack {
                            Text(group.title)
                                .font(.headline)
                                .foregroundStyle(group.key == .overdue ? AppColors.red : AppColors.ink)
                            Spacer()
                            Text("\(group.tasks.count)件")
                                .font(.subheadline)
                                .foregroundStyle(AppColors.sub)
                        }
                        .padding(.top, 18)
                        .padding(.bottom, 2)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 120)
        }
        .refreshable { await viewModel.reload() }
    }

    @ViewBuilder
    private var emptyState: some View {
        let status = viewModel.selectedTab
        let filtered = viewModel.hasActiveFilters
        if let error = viewModel.errors[status], viewModel.baseTasks.isEmpty {
            // 取得失敗時は「タスクがない」とは出さない。
            ContentUnavailableView {
                Label("一覧を取得できません", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error.listMessage)
            } actions: {
                Button("もう一度試す") { Task { await viewModel.load(status) } }
                    .buttonStyle(.borderedProminent)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView {
                Label(filtered ? "条件に合うタスクはありません" : (status == .active ? "未完了のタスクはありません" : "完了したタスクはありません"),
                      systemImage: "checklist")
            } description: {
                Text(filtered
                     ? (viewModel.selectedTags.count > 1 ? "選んだタグをすべて含むタスクだけを表示しています。" : "")
                     : (status == .active ? "追加すると、期限は今日になります。" : ""))
            } actions: {
                if filtered {
                    Button("絞り込みを解除") { viewModel.clearFilters() }
                        .buttonStyle(.borderedProminent)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    // MARK: - ドック

    private var dock: some View {
        VStack(spacing: 10) {
            if let toast = viewModel.toast {
                HStack {
                    Text(toast.text)
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    if let actionTitle = toast.actionTitle {
                        Button(actionTitle) { viewModel.runToastAction() }
                            .font(.subheadline.weight(.bold))
                    } else {
                        Button("閉じる") { viewModel.dismissToast() }
                            .font(.subheadline.weight(.bold))
                    }
                }
                .foregroundStyle(AppColors.onToast)
                .padding(.horizontal, 16)
                .frame(minHeight: 50)
                .background(AppColors.toast, in: RoundedRectangle(cornerRadius: 14))
            }
            Button {
                sheet = .new(initialTags: viewModel.selectedTags,
                             initialCategory: viewModel.category)
            } label: {
                Text("タスクを追加")
                    .font(.title3.weight(.black))
                    .frame(maxWidth: .infinity, minHeight: 56)
            }
            .buttonStyle(.borderedProminent)
            .tint(AppColors.selected)
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .padding(.bottom, 8)
        .background(
            LinearGradient(colors: [.clear, AppColors.background],
                           startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea(edges: .bottom)
        )
    }

    // MARK: - テキスト

    private var todayTitle: String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let comps = calendar.dateComponents([.year, .month, .day], from: Date())
        let weekday = calendar.component(.weekday, from: Date())
        let weekdayName = calendar.shortWeekdaySymbols[weekday - 1]
        let currentYear = calendar.component(.year, from: Date())
        let year = comps.year == currentYear ? "" : "\(comps.year ?? currentYear)年"
        return "\(year)\(comps.month ?? 0)月\(comps.day ?? 0)日（\(weekdayName)）"
    }

    private var summaryText: String {
        let active = viewModel.tasks[.active]
        let archive = viewModel.tasks[.archive]
        switch viewModel.selectedTab {
        case .active:
            guard let active else {
                return viewModel.errors[.active] != nil ? "一覧を取得できません" : "読み込み中"
            }
            let now = Date()
            let late = active.filter { $0.due.map { $0 < now.addingTimeInterval(-60) } ?? false }.count
            let todayCount = active.filter { task in
                guard let due = task.due else { return false }
                return CalendarDate.isSameDay(due, Date(), in: timeZone)
                    && !(due < now.addingTimeInterval(-60))
            }.count
            return "今日が期限 \(todayCount)件" + (late > 0 ? "、期限切れ \(late)件" : "")
        case .archive:
            guard let archive else {
                return viewModel.errors[.archive] != nil ? "一覧を取得できません" : "読み込み中"
            }
            return "完了 \(archive.count)件"
        }
    }

    private var conditionText: String {
        var parts: [String] = []
        if let category = viewModel.category { parts.append("カテゴリ「\(category)」") }
        if !viewModel.selectedTags.isEmpty {
            parts.append(viewModel.selectedTags.map { "「\($0)」" }.joined(separator: "かつ"))
        }
        return parts.joined(separator: "、") + " \(viewModel.visibleTasks.count)件"
    }
}
