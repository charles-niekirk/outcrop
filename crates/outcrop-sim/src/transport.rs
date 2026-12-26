//! In-process connections: a pair of bounded channels.

use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use outcrop_protocol::{ClientMsg, ClientTransport, ServerMsg, ServerTransport};
use outcrop_types::{Error, Result};
use serde::{Serialize, de::DeserializeOwned};

/// Messages that fit into each direction. The server stops streaming columns long before this
/// (see `view`), so that everything else has room even if the client pauses for a while.
pub(crate) const CAPACITY: usize = 1024;

/// How an in-process client and the server exchange messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransportKind {
    /// Messages are handed over as they are, and share their `Arc`s.
    #[default]
    Local,
    /// Every message is encoded and decoded, as it would be over a network.
    Serialized,
}

/// The server's end. `Sync` because it lives in a component, which bevy_ecs asks for.
pub(crate) type ServerEnd = Box<dyn ServerTransport + Sync>;

pub(crate) fn pair(kind: TransportKind) -> (Box<dyn ClientTransport>, ServerEnd) {
    match kind {
        TransportKind::Local => {
            let (client, server) = ends();
            (Box::new(Local(client)), Box::new(Local(server)))
        }
        TransportKind::Serialized => {
            let (client, server) = ends();
            (Box::new(Serialized(client)), Box::new(Serialized(server)))
        }
    }
}

/// One end of a connection that sends `Out` and receives `In`.
pub(crate) struct End<Out, In> {
    sender: Sender<Out>,
    receiver: Receiver<In>,
}

fn ends<ToServer, ToClient>() -> (End<ToServer, ToClient>, End<ToClient, ToServer>) {
    let (to_server, from_client) = bounded(CAPACITY);
    let (to_client, from_server) = bounded(CAPACITY);
    let client = End {
        sender: to_server,
        receiver: from_server,
    };
    let server = End {
        sender: to_client,
        receiver: from_client,
    };
    (client, server)
}

impl<Out, In> End<Out, In> {
    fn send(&self, msg: Out) -> Result<()> {
        self.sender.try_send(msg).map_err(|error| match error {
            TrySendError::Full(_) => Error::Full,
            TrySendError::Disconnected(_) => Error::Disconnected,
        })
    }

    fn try_recv(&self) -> Result<Option<In>> {
        match self.receiver.try_recv() {
            Ok(msg) => Ok(Some(msg)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Error::Disconnected),
        }
    }
}

struct Local<Out, In>(End<Out, In>);

impl ClientTransport for Local<ClientMsg, ServerMsg> {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        self.0.send(msg)
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        self.0.try_recv()
    }
}

impl ServerTransport for Local<ServerMsg, ClientMsg> {
    fn send(&mut self, msg: ServerMsg) -> Result<()> {
        self.0.send(msg)
    }

    fn try_recv(&mut self) -> Result<Option<ClientMsg>> {
        self.0.try_recv()
    }

    fn unread(&self) -> usize {
        self.0.sender.len()
    }
}

struct Serialized(End<Vec<u8>, Vec<u8>>);

impl Serialized {
    fn encode(&self, msg: &impl Serialize) -> Result<()> {
        // This end is the only sender, so there is still room after encoding. Encoding a column
        // only to throw it away would be a waste.
        if self.0.sender.is_full() {
            return Err(Error::Full);
        }
        let bytes = postcard::to_stdvec(msg);
        // Only a type that postcard cannot represent fails here, and the messages have none.
        self.0.send(bytes.expect("every message can be encoded"))
    }

    fn decode<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        let Some(bytes) = self.0.try_recv()? else {
            return Ok(None);
        };
        match postcard::take_from_bytes(&bytes) {
            Ok((msg, [])) => Ok(Some(msg)),
            Ok((_, rest)) => Err(Error::Decode(format!("{} bytes left over", rest.len()))),
            Err(error) => Err(Error::Decode(error.to_string())),
        }
    }
}

impl ClientTransport for Serialized {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        self.encode(&msg)
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        self.decode()
    }
}

impl ServerTransport for Serialized {
    fn send(&mut self, msg: ServerMsg) -> Result<()> {
        self.encode(&msg)
    }

    fn try_recv(&mut self) -> Result<Option<ClientMsg>> {
        self.decode()
    }

    fn unread(&self) -> usize {
        self.0.sender.len()
    }
}

/// A serialized connection whose client end takes any bytes.
#[cfg(test)]
pub(crate) fn raw_pair() -> (End<Vec<u8>, Vec<u8>>, ServerEnd) {
    let (client, server) = ends();
    (client, Box::new(Serialized(server)))
}

#[cfg(test)]
impl End<Vec<u8>, Vec<u8>> {
    pub fn send_bytes(&self, bytes: &[u8]) {
        self.send(bytes.to_vec()).unwrap();
    }

    pub fn recv_msg(&self) -> Result<Option<ServerMsg>> {
        let bytes = self.try_recv()?;
        Ok(bytes.map(|bytes| postcard::from_bytes(&bytes).unwrap()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use outcrop_types::ColumnPos;
    use outcrop_world::Column;

    const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];

    #[test]
    fn messages_arrive_in_order_and_then_the_end() {
        for kind in BOTH {
            let (mut client, mut server) = pair(kind);
            assert!(matches!(client.try_recv(), Ok(None)));
            for distance in 0..3 {
                client.send(ClientMsg::SetViewDistance(distance)).unwrap();
            }
            let column = Arc::new(Column::empty(ColumnPos::new(1, 2)));
            server
                .send(ServerMsg::ColumnLoaded(Arc::clone(&column)))
                .unwrap();
            assert_eq!(server.unread(), 1);

            drop(client);
            for distance in 0..3 {
                let msg = server.try_recv().unwrap();
                assert_eq!(msg, Some(ClientMsg::SetViewDistance(distance)));
            }
            assert!(matches!(server.try_recv(), Err(Error::Disconnected)));
            let sent = server.send(ServerMsg::ColumnLoaded(column));
            assert!(matches!(sent, Err(Error::Disconnected)));
        }
    }

    #[test]
    fn only_the_local_transport_shares_memory() {
        for kind in BOTH {
            let (mut client, mut server) = pair(kind);
            let column = Arc::new(Column::empty(ColumnPos::new(1, 2)));
            server
                .send(ServerMsg::ColumnLoaded(Arc::clone(&column)))
                .unwrap();
            let Ok(Some(ServerMsg::ColumnLoaded(received))) = client.try_recv() else {
                panic!("no column");
            };
            assert_eq!(received, column);
            let shared = Arc::ptr_eq(&received, &column);
            assert_eq!(shared, kind == TransportKind::Local);
        }
    }

    #[test]
    fn a_full_channel_refuses_and_recovers() {
        for kind in BOTH {
            let (mut client, mut server) = pair(kind);
            let msg = || ServerMsg::ColumnUnloaded(ColumnPos::new(3, 4));
            for _ in 0..CAPACITY {
                server.send(msg()).unwrap();
            }
            assert!(matches!(server.send(msg()), Err(Error::Full)));
            assert_eq!(server.unread(), CAPACITY);
            assert_eq!(client.try_recv().unwrap(), Some(msg()));
            server.send(msg()).unwrap();

            for _ in 0..CAPACITY {
                client.send(ClientMsg::Goodbye).unwrap();
            }
            assert!(matches!(client.send(ClientMsg::Goodbye), Err(Error::Full)));
        }
    }

    #[test]
    fn garbage_is_a_decode_error() {
        let (client, mut server) = raw_pair();
        let goodbye = postcard::to_stdvec(&ClientMsg::Goodbye).unwrap();
        let too_long = [&goodbye[..], &[0]].concat();
        for bytes in [&[][..], &[0xFF; 40], &too_long] {
            client.send_bytes(bytes);
            assert!(matches!(server.try_recv(), Err(Error::Decode(_))));
        }
        // One bad message does not spoil the next.
        client.send_bytes(&goodbye);
        assert_eq!(server.try_recv().unwrap(), Some(ClientMsg::Goodbye));
    }
}
