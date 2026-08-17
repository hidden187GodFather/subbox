// Реэкспорт сгенерированного gRPC кода для остальных крейтов workspace.
// Все типы и трейты доступны через `subbox_proto::subbox::*`.

pub mod subbox {
    // Файл генерируется tonic-build в OUT_DIR при сборке крейта.
    include!(concat!(env!("OUT_DIR"), "/subbox.v1.rs"));
}

// Удобные алиасы для самых частых импортов в других крейтах.
// Клиенты используются tg-bot и web-server; сервера — db-server.
pub use subbox::db_service_client::DbServiceClient;
pub use subbox::db_service_server::{DbService, DbServiceServer};
pub use subbox::health_server::{Health, HealthServer};
