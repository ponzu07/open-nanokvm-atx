//! プログラムの間の取り決め。

pub mod video;

/// 設定の1行目。区画に設定が入っているかを見分ける。
pub const SETTINGS_HEADER: &str = "open-nanokvm-atx 1";

/// 設定の「名前 値」の行から値を取り出す。
pub fn setting<'a>(settings: &'a str, name: &str) -> Option<&'a str> {
    settings
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
}

/// サーバーがinitに送る、1バイトの依頼。サーバーの標準入力がinitにつながっている。
pub mod request {
    /// 誰かがログインした。
    pub const LOGGED_IN: u8 = 0;
    /// 今のファームウェアのまま、本体を再起動する。
    pub const RESTART: u8 = 1;
    /// 純正のシステムを起動する。
    pub const STOCK: u8 = 2;
}

/// 映像プログラムがサーバーへ送る1件の種類。
///
/// 1件は、続きの長さ(u32、リトルエンディアン)、種類(1バイト)、中身の順に並ぶ。
/// サーバーは種類と中身をそのままブラウザーへ渡す。
pub mod packet {
    /// 映像の状態(UTF-8の文字列)。変化がなくても、1秒に1回は送る。
    pub const STATUS: u8 = 0;
    /// 前のフレームがないと復号できないフレーム(H.264、Annex B)。
    pub const DELTA: u8 = 1;
    /// 単独で復号できるフレーム。
    pub const KEY: u8 = 2;
}

/// サーバーが映像プログラムへ送る指示(u32、リトルエンディアン)。ほかの値はビットレート(kbit/s)を表す。
pub mod command {
    /// 次のフレームを、単独で復号できるものにする。
    pub const KEY: u32 = 0;
    /// 次のフレームを送る。最初の1枚のほかは、これが届くまで送らない。
    pub const NEXT: u32 = 1;
}

#[cfg(test)]
mod tests {
    use super::setting;

    #[test]
    fn finds_the_whole_name_only() {
        let settings = "open-nanokvm-atx 1\nhostname kvm\nhost other\nempty\n";
        assert_eq!(setting(settings, "hostname"), Some("kvm"));
        assert_eq!(setting(settings, "host"), Some("other"));
        assert_eq!(setting(settings, "empty"), None);
        assert_eq!(setting(settings, "mac"), None);
    }
}
