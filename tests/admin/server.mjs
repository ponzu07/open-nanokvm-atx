// 機器の代わりのサーバー。node server.mjs 名前 ポート
// 何か送られたら記録するので、オンラインの確認が接続だけで終わることを確かめられる。
import { createServer } from 'node:net';

const [name, port] = process.argv.slice(2);

createServer((socket) => {
  socket.on('error', () => {});
  socket.on('data', () => {
    console.log(`${name}: 要求が届いた`);
    socket.end(`HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<h1>${name}</h1>`);
  });
}).listen(port);
