// En développement, l'API est servie par `cargo run` sur le port 8787.
export default { server: { proxy: { '/api': 'http://127.0.0.1:8787' } } };
