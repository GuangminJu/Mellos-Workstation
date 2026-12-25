# mellos-store

负责 SQLite 持久化存储与 schema 迁移：工作区（含紧急停止状态）、各单元最近一次会话状态、单元间历史消息、单元待收信箱（inbox），以及双向翻译缓存（translation_cache）。
