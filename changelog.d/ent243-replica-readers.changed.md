- A read replica says in its log when it lets more people read a dataset than its leader does. A
  replica takes over the data, not the leader's `--auth-config`, policies and `--limits`: the
  [reference](docs/server.md#read-replicas) and the guide now say so, with an example.
