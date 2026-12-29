# Glossary

| Word | Meaning |
| --- | --- |
| **Accepted** | Harmos has a write and will store it. Not yet safe in a crash |
| **Activation** | One run of a plugin, from connecting to ending. A restart is a new one |
| **Application** | Your program, described to Harmos by a type that implements `Application` |
| **Attempt** | One try of an operation |
| **Backend** | The code that puts data on a disk or in a database |
| **Barrier** | A change that undo does not go behind |
| **Bundle** | A plugin packed as one file, with checksums |
| **Catalog** | A list of operations or types, registered together |
| **Change** | A value that describes one edit of the state. In code, a type that implements `Transaction` |
| **Client** | A program that calls your application over the network |
| **Cut** | The moment that a query shows |
| **Declaration** | What a plugin says about itself when it starts |
| **Demand** | How many readers a stream has |
| **Fingerprint** | A checksum of an operation's name and messages, or of a type's shape |
| **Focus** | The kind of changes that undo and redo look at |
| **Gap** | Rows that a reader missed, with their number |
| **Host** | The application that a plugin is connected to |
| **Invocation** | One call of an operation, with all its attempts |
| **Journal** | The list of all changes, in order |
| **Lane** | A queue that says how much work runs at the same time |
| **Managed plugin** | A plugin that the host starts and ends. The opposite is a remote plugin |
| **Observer** | The function of a plugin that takes samples when the host asks |
| **Page token** | What you send back to get the next page |
| **Policy** | An operation's deadlines and retries |
| **Position** | The number of a change in the history, or of a row in storage |
| **Principal** | Who made a change |
| **Projection** | A result that storage keeps up to date, such as an average per minute |
| **Receipt** | The proof of a write: its position, and whether it is saved |
| **Resource** | Something the application lends to handlers, such as a connection |
| **Runtime** | The part of Harmos that runs inside your application |
| **Saved** | The backend has confirmed that the data survives a crash |
| **Scope** | A text that a caller attaches and every inner call receives |
| **Service** | A function that runs as long as the application does. In gRPC, a group of methods |
| **Snapshot** | A copy of the state from which recovery can start |
| **Visibility** | Who may call an operation: private, protected or public |
| **Window** | The latest rows of a stream, kept in memory. For a plugin, a group of samples the host asks for at once |
