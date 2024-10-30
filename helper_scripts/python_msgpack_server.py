# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

import socket
import msgpack
import json
from io import BytesIO

# Create a TCP/IP socket
sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)

# Bind the socket to a specific address and port
server_address = ('localhost', 8183)
print(f'Starting up on {server_address[0]} port {server_address[1]}')
sock.bind(server_address)

# Listen for incoming connections
sock.listen(1)

# Wait for a connection
print('Waiting for a connection')
connection, client_address = sock.accept()
try:
    print('Connection from', client_address)

    # Receive the entire message
    # data = b''
    # while True:
    #     packet = connection.recv(50)
    #     if not packet:
    #         break
    #     data += packet

    total = 0
    stream = connection
    unpacker = msgpack.Unpacker()
    while True:
        buf = connection.recv(128*1024*1024)
        if not buf:
            break
        # #print bytes
        # print(buf)
        # break
        unpacker.feed(buf)
        # print("tried")
        # for o in unpacker:
        #     print(o)
        for o in unpacker:
            total += 1
            # print(o)
            # break out of main loop

finally:
    # Clean up the connection
    connection.close()

print(f"Received {total} messages")
print('Closing socket')
sock.close()
