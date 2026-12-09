//! The repository contract run against SQLite (`:memory:`).

use std::sync::Arc;

use om_core::Repositories;
use om_core::testing::ManualClock;

async fn sqlite(clock: Arc<ManualClock>) -> Repositories {
    om_repo::open_in_memory(clock).await.unwrap()
}

om_core::repository_contract_tests!(sqlite);
