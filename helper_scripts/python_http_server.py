# Copyright 2026 Everpure
# SPDX-License-Identifier: Apache-2.0

# write a python HTTP server that prints anything that comes on POST [/] and returns a 200 status code

import http.server

class MyHandler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        # print headers
        content_length = int(self.headers['Content-Length'])
        body = self.rfile.read(content_length)
        print(body)
        self.send_response(200)
        self.end_headers()

server = http.server.HTTPServer(('localhost', 5171), MyHandler)
server.serve_forever()
