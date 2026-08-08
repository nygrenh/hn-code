#![forbid(unsafe_code)]

use client_core::Client;
use codec_json::JsonCodec;
use id_base::Id;
use replica_sqlite::SqliteReplicaStore;

fn main() {
    let runtime = process_base::runtime_base::tokio::runtime::Runtime::new()
        .expect("client runtime must start");
    runtime.block_on(async {
        let store = SqliteReplicaStore::connect("sqlite::memory:")
            .await
            .expect("replica database must open");
        let client = Client::load(store, Id::new_v4())
            .await
            .expect("replica must load");
        let frame = client.append_message_command(Id::new_v4(), "demo command");
        let bytes = JsonCodec::default()
            .encode(&frame)
            .expect("frame must encode");
        println!("prepared {} protocol bytes", bytes.len());
    });
}
