//! Search across languages: case and accents do not matter, and text in scripts written
//! without spaces (Japanese, Chinese, Thai) is found without a dictionary.

use crate::support::{Env, reply, texts, user};

#[test]
fn accents_and_case_do_not_matter_and_japanese_is_found_by_word() {
    let env = Env::new();
    env.database_tooling_chat();
    env.report_chat_and_descaler_chat();
    env.conversation(
        &[user("¿Cuál es la contraseña del módem de José?"), reply("La contraseña del módem está en la etiqueta inferior.")],
        "",
    );
    env.conversation(&[user("東京都の予算について教えてください"), reply("東京都の予算は一般会計と特別会計に分かれています。")], "");
    env.sync();
    assert!(env.search("CONTRASENA MODEM").iter().any(|h| h.text.contains("contraseña")));
    let japanese = env.search("予算 一般会計");
    assert!(japanese.iter().any(|h| h.text == "東京都の予算は一般会計と特別会計に分かれています。"), "{japanese:?}");
}

#[test]
fn chinese_is_found_by_the_stretches_of_a_question() {
    let env = Env::new();
    env.report_chat_and_descaler_chat();
    let file = env.conversation(&[user("我们应该用什么数据库迁移工具?"), reply("用Flyway吧,它用版本化的SQL文件管理数据库迁移。")], "");
    env.conversation(&[user("周末去哪里爬山比较好?"), reply("可以去香山,秋天的红叶很漂亮。")], "");
    env.sync();
    let hits = env.search("数据库迁移用的是哪个工具");
    assert!(hits.iter().any(|h| h.file == file && h.text.contains("Flyway")), "{:?}", texts(&hits));
    assert!(hits.iter().all(|h| h.file == file), "{:?}", texts(&hits));
    // The text comes back as it was written, not as it was indexed
    assert!(hits.iter().any(|h| h.text == "用Flyway吧,它用版本化的SQL文件管理数据库迁移。"));
    let hit = hits.iter().find(|h| h.role == "assistant").unwrap();
    assert_eq!(hit.context.as_ref().unwrap().text, "我们应该用什么数据库迁移工具?");
    // A question about something else finds nothing
    assert_eq!(env.search("北京烤鸭怎么做"), []);
}

#[test]
fn a_word_is_found_inside_a_longer_one_in_scripts_without_spaces() {
    let env = Env::new();
    let file = env.conversation(&[user("データベースの移行はどうしますか"), reply("データベースの移行にはFlywayを使います。")], "");
    env.sync();
    assert!(env.search("データ 移行").iter().any(|h| h.file == file));
    // The characters have to stand side by side, in that order
    assert_eq!(env.search("ベタ行移"), []);
    let thai = env.conversation(&[user("รหัสผ่านไวไฟคืออะไร"), reply("รหัสผ่านไวไฟอยู่ใต้เราเตอร์")], "");
    env.sync();
    assert!(env.search("รหัสผ่าน").iter().any(|h| h.file == thai));
}

#[test]
fn decomposed_nfd_japanese_voiced_kana_and_hangul_match_and_preserve_original_text() {
    let env = Env::new();
    // NFD "か\u{3099}き" ("がき") and NFD Hangul Jamo "\u{1100}\u{1161}\u{11ab}\u{1100}\u{1175}" ("간기")
    let nfd_ja = "庭のか\u{3099}きの木が実をつけました。";
    let file_ja = env.conversation(&[user("庭の木はどうなりましたか"), reply(nfd_ja)], "");
    let nfd_ko = "문서 \u{1100}\u{1161}\u{11ab}\u{1100}\u{1175} 보관은 금고에 합니다.";
    let file_ko = env.conversation(&[user("보관 위치"), reply(nfd_ko)], "");
    env.sync();

    let hits_ja = env.search("がき 実");
    assert!(hits_ja.iter().any(|h| h.file == file_ja && h.text == nfd_ja), "{hits_ja:?}");
    let hits_ja_nfd = env.search("か\u{3099}き 実");
    assert!(hits_ja_nfd.iter().any(|h| h.file == file_ja && h.text == nfd_ja), "{hits_ja_nfd:?}");

    let hits_ko = env.search("간기 금고");
    assert!(hits_ko.iter().any(|h| h.file == file_ko && h.text == nfd_ko), "{hits_ko:?}");
}
