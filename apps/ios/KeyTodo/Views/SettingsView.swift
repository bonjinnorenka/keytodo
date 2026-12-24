import SwiftUI

/// S3互換ストレージの接続設定。R2以外のエンドポイントも指定できる。
/// 認証情報はKeychainに保存される。
struct SettingsView: View {
    /// 初回セットアップ時はtrue。閉じるボタンを出さない。
    var isFirstRun: Bool = false

    @Environment(AppModel.self) private var appModel
    @Environment(\.dismiss) private var dismiss

    @State private var endpoint = ""
    @State private var region = ""
    @State private var bucket = ""
    @State private var rootPrefix = "keytodo"
    @State private var accessKeyId = ""
    @State private var secretAccessKey = ""
    @State private var sessionToken = ""
    @State private var addressingStyle: StorageSettings.AddressingStyle = .path
    @State private var copyMode: StorageSettings.CopyMode = .auto
    @State private var timeZone = TimeZone.current.identifier
    @State private var showAdvanced = false

    @State private var message: String?
    @State private var isTesting = false
    @State private var isSaving = false

    var body: some View {
        Form {
            if appModel.keychainReadError {
                Section {
                    Text("保存済みの設定をKeychainから読み取れませんでした。端末のロックを解除して開き直すか、入力し直して保存してください。")
                        .foregroundStyle(AppColors.red)
                }
            }

            if let repositoryError = appModel.repositoryError {
                Section {
                    Text(repositoryError.message)
                        .foregroundStyle(AppColors.red)
                }
            }

            if let message {
                Section {
                    Text(message)
                        .foregroundStyle(message.hasPrefix("✓") ? Color.green : AppColors.red)
                }
            }

            Section {
                presetMenu
            } header: {
                Text("サービス")
            } footer: {
                Text("S3互換のオブジェクトストレージなら何でも使えます。")
            }

            Section("接続先") {
                TextField("エンドポイント (例: https://<account>.r2.cloudflarestorage.com)", text: $endpoint)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("リージョン (R2は auto)", text: $region)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("バケット", text: $bucket)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("ルートプレフィックス (空ならバケット直下)", text: $rootPrefix)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }

            Section {
                TextField("アクセスキーID", text: $accessKeyId)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                SecureField("シークレットアクセスキー", text: $secretAccessKey)
                SecureField("セッショントークン (一時クレデンシャル用・通常は空)", text: $sessionToken)
            } header: {
                Text("認証情報")
            } footer: {
                Text("Keychainに保存され、アプリのバイナリには含まれません。")
            }

            Section("その他") {
                TextField("タイムゾーン (IANA名。例: Asia/Tokyo)", text: $timeZone)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                DisclosureGroup("詳細設定", isExpanded: $showAdvanced) {
                    Picker("アドレッシング", selection: $addressingStyle) {
                        Text("パス方式 (endpoint/bucket/key)").tag(StorageSettings.AddressingStyle.path)
                        Text("仮想ホスト方式 (bucket.endpoint/key)").tag(StorageSettings.AddressingStyle.virtualHosted)
                    }
                    Picker("コピー方式", selection: $copyMode) {
                        Text("自動").tag(StorageSettings.CopyMode.auto)
                        Text("ネイティブCOPYのみ").tag(StorageSettings.CopyMode.native)
                        Text("常にGET/PUT").tag(StorageSettings.CopyMode.getPut)
                    }
                }
            }

            Section {
                Button(isTesting ? "接続中…" : "接続テスト") {
                    Task { await testConnection() }
                }
                .disabled(isTesting || isSaving)

                Button(isSaving ? "保存中…" : "保存") {
                    Task { await save() }
                }
                .disabled(isSaving || isTesting)

                if appModel.settings != nil {
                    Button("保存済みの設定を削除", role: .destructive) {
                        KeychainStore.delete()
                        appModel.reload()
                        message = "設定を削除しました"
                    }
                }
            }
        }
        .navigationTitle(isFirstRun ? "KeyTodoへようこそ" : "接続設定")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !isFirstRun {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完了") { dismiss() }
                }
            }
        }
        .onAppear(perform: loadCurrent)
    }

    // MARK: - プリセット

    private var presetMenu: some View {
        Menu {
            Button("Cloudflare R2") { applyPreset(.r2) }
            Button("AWS S3") { applyPreset(.aws) }
            Button("MinIO (ローカル)") { applyPreset(.minio) }
        } label: {
            Label("プリセットを入力", systemImage: "square.and.arrow.down")
        }
    }

    private enum Preset {
        case r2, aws, minio
    }

    private func applyPreset(_ preset: Preset) {
        switch preset {
        case .r2:
            endpoint = "https://<ACCOUNT_ID>.r2.cloudflarestorage.com"
            region = "auto"
            bucket = "keytodo"
            rootPrefix = "keytodo"
            addressingStyle = .path
            timeZone = TimeZone.current.identifier
        case .aws:
            endpoint = "https://s3.ap-northeast-1.amazonaws.com"
            region = "ap-northeast-1"
            bucket = ""
            rootPrefix = "keytodo"
            addressingStyle = .virtualHosted
        case .minio:
            endpoint = "http://localhost:9000"
            region = "us-east-1"
            bucket = "keytodo"
            rootPrefix = "keytodo"
            addressingStyle = .path
        }
        message = nil
    }

    // MARK: - 保存・テスト

    private func currentSettings() -> StorageSettings {
        StorageSettings(
            endpoint: endpoint.trimmingCharacters(in: .whitespaces),
            region: region.trimmingCharacters(in: .whitespaces),
            bucket: bucket.trimmingCharacters(in: .whitespaces),
            accessKeyId: accessKeyId.trimmingCharacters(in: .whitespaces),
            secretAccessKey: secretAccessKey,
            sessionToken: sessionToken.isEmpty ? nil : sessionToken,
            rootPrefix: rootPrefix.trimmingCharacters(in: .whitespaces),
            addressingStyle: addressingStyle,
            copyMode: copyMode,
            timeZone: timeZone.trimmingCharacters(in: .whitespaces)
        )
    }

    private func loadCurrent() {
        let settings = appModel.settings ?? .default
        endpoint = settings.endpoint
        region = settings.region
        bucket = settings.bucket
        rootPrefix = settings.rootPrefix
        accessKeyId = settings.accessKeyId
        secretAccessKey = settings.secretAccessKey
        sessionToken = settings.sessionToken ?? ""
        addressingStyle = settings.addressingStyle
        copyMode = settings.copyMode
        timeZone = settings.timeZone
    }

    private func save() async {
        let settings = currentSettings()
        guard settings.isComplete else {
            message = "エンドポイント・リージョン・バケット・アクセスキーを入力してください"
            return
        }
        isSaving = true
        defer { isSaving = false }
        do {
            try appModel.saveSettings(settings)
            message = "✓ 保存しました"
            try? await Task.sleep(for: .seconds(1))
            dismiss()
        } catch {
            message = "保存に失敗しました: \(error.localizedDescription)"
        }
    }

    /// 保存せずに接続だけ試す。
    private func testConnection() async {
        let settings = currentSettings()
        guard settings.isComplete else {
            message = "エンドポイント・リージョン・バケット・アクセスキーを入力してください"
            return
        }
        isTesting = true
        defer { isTesting = false }
        do {
            let repository = try CoreTaskRepository(settings: settings)
            _ = try await repository.list(TaskFilter(status: .active))
            message = "✓ 接続できました"
        } catch let error as RepositoryError {
            message = error.message
        } catch {
            message = "接続できませんでした"
        }
    }
}
