# The catalogue holds no user data

The main frontend, a Pinterest-like app in its own repository, keeps its users, boards and saves in its own database and refers to Images by their Catalogue API id. The catalogue knows Clients, which are applications, and Admins, who sign in to the Admin Console, but no end users. So an Image's id never changes, the id of a merged Designer or Collection keeps resolving to the one it was merged into, and the Catalogue API fetches many Images by id in one request to draw a board.
