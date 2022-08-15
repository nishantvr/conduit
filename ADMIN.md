# Admin on a Conduit Server

Administration functions are exposed via an admin chat bot through the Admin room.  

## Getting access to the admin room

The first Admin account should get access when the server is created.  Admins can grant access to others by inviting them to the room.

## Executing commands

In the admin room, send a chat @ the admin user.  Start with `@conduit:your-server help` and it will return:

```
USAGE:
@conduit:(your-server): <COMMAND>

OPTIONS:
-h, --help: Print help information
-V, --version: Print version information

COMMANDS:
create-user: Create a new user
database-memory-usage: Print database memory usage statistics
deactivate-all: Deactivate a list of users
deactivate-user: Deactivate a user
disable-room: Disables incoming federation handling for a room
enable-room: Enables incoming federation handling for a room again
get-auth-chain: Get the auth_chain of a PDU
get-pdu: Retrieve and print a PDU by ID from the Conduit database
help: Print this message or the help of the given command(s)
incoming-federation: List all rooms we are currently handling an incoming pdu from
list-appservices: List all the currently registered appservices
list-local-users: List users in the database
list-rooms: List all rooms the server knows about
parse-pdu: Parse and print a PDU from a JSON
register-appservice: Register an appservice using its registration YAML
reset-password: Reset user password
show-config: Show configuration values
unregister-appservice: Unregister an appservice using its ID
```

Execute commands in a similar manner, tagging `@conduit:your-server <command here>`
