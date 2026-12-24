import Foundation
import Observation

/// アプリ全体の状態。接続設定を読み、リポジトリを組み立てる。
@Observable
final class AppModel {
    /// Keychainに保存された接続設定。未設定ならnil。
    private(set) var settings: StorageSettings?
    /// 設定から組み立てたリポジトリ。未設定/不正ならnil。
    private(set) var repository: (any TaskRepository)?
    /// リポジトリ生成時のエラー(設定不備など)。
    private(set) var repositoryError: RepositoryError?
    /// Keychainの読み取りに失敗したか。未設定とは区別する。
    private(set) var keychainReadError = false

    init() {
        reload()
    }

    /// Keychainから読み直してリポジトリを組み立てる。
    func reload() {
        do {
            settings = try KeychainStore.load()
            keychainReadError = false
        } catch {
            settings = nil
            keychainReadError = true
        }
        rebuild()
    }

    /// 設定を保存してリポジトリを作り直す。
    func saveSettings(_ newSettings: StorageSettings) throws {
        try KeychainStore.save(newSettings)
        settings = newSettings
        keychainReadError = false
        rebuild()
    }

    /// プレビュー・テスト用。リポジトリを直接差し込む。
    convenience init(repository: any TaskRepository, settings: StorageSettings? = nil) {
        self.init()
        self.repository = repository
        self.settings = settings
        self.repositoryError = nil
    }

    private func rebuild() {
        guard let settings, settings.isComplete else {
            repository = nil
            repositoryError = settings == nil ? nil : .config("接続設定が未入力です")
            return
        }
        do {
            repository = try CoreTaskRepository(settings: settings)
            repositoryError = nil
        } catch let error as RepositoryError {
            repository = nil
            repositoryError = error
        } catch {
            repository = nil
            repositoryError = .config("接続設定を確認してください")
        }
    }

    /// 期限の解釈・表示に使うタイムゾーン。
    var timeZone: TimeZone {
        settings?.timeZoneObject ?? .current
    }
}
