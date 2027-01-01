mod edge;
mod hub;
mod vault;

fn main() {
    let _ = (
        edge::EDGE_READY,
        hub::HUB_READY,
        vault::VAULT_READY,
        molo_net_proto::PROTO_VERSION,
    );
}
