# DirectLink 0.1 · escritorio

[Descargar instaladores](https://github.com/juanPabloOrmeno/DirectLink/releases/latest) · [GitHub Actions](https://github.com/juanPabloOrmeno/DirectLink/actions/workflows/release.yml)

Chat y archivos entre dos dispositivos activos. Rust, Tauri 2, Iroh (QUIC autenticado y cifrado), React y TypeScript. Usa un protocolo propio por bloques, inspirado en BitTorrent. No abre torrents ni usa trackers.

## Probar con dos equipos

1. Abre DirectLink en ambos. En macOS permite acceso a la red local y al llavero cuando el sistema lo solicite.
2. En A elige **Nueva conexión → Generar invitación → Copiar invitación**. Envía el código `directlink:…` por un medio privado. La identidad pública de 64 caracteres no sirve como invitación. El código incluye direcciones de red, identidad pública y un secreto temporal. Es Base64, no está cifrado. Caduca en 24 horas, al regenerarlo o al cerrar A. Una vez vinculados, las transferencias no caducan.
3. En B pega el código en **Nueva conexión**, escribe el alias local de A y pulsa **Conectar**.
4. Compara la identidad que aparece en A con la de B (pulsa **Mi identidad** en B para copiarla). Ponle un alias en A y acepta.
5. Selecciona el contacto. Envía mensajes o adjunta un archivo con el clip. El destinatario elige **Guardar** y un nombre que todavía no exista.
6. Para comprobar la reanudación, interrumpe la red con una descarga a medias y vuelve a conectarla. Conserva el original en su ruta y el archivo oculto `.directlink-….part` junto al destino. La aplicación vuelve a comprobar los bloques guardados y solo pide los faltantes o dañados.

Los mensajes requieren conexión en el momento del envío. Las ofertas de archivos pendientes se reintentan automáticamente. El chat y los contactos se conservan localmente en un registro SQLite cifrado con AES-256-GCM-SIV. La clave de la base se guarda en el almacén de credenciales del sistema. El archivo recibido y sus partes se guardan sin cifrado adicional en el disco. La conexión cifra tanto el contenido como los metadatos de aplicación.

## Red

- Predeterminado: directo, sin servicio de descubrimiento ni relay. En la misma LAN basta con permitir UDP 48576. En redes distintas, A puede redirigir un puerto UDP del router al 48576 de su equipo e incluir `IP_PUBLICA:PUERTO_EXTERNO` al generar el código. Si ambos cambian de dirección y no se encuentran, genera una invitación nueva. La identidad persiste.
- Opcional: en ambos equipos selecciona **Nueva conexión → Modo Internet → Activar modo Internet**. Sal completamente (⌘Q en macOS), vuelve a abrir DirectLink y genera una nueva invitación. También puedes iniciar ambos clientes con `DIRECTLINK_RELAY=1`. Esto habilita descubrimiento y relays públicos de Iroh. Los servicios auxiliares pueden observar metadatos de conexión. Útil si ambos están detrás de CGNAT. No requiere desplegar infraestructura propia.
- «Contactando» indica que aún no hay respuesta. «Solicitud recibida» confirma que la aplicación del otro equipo recibió la petición y la registró para que la acepte el usuario. Comprueba la ventana de DirectLink en el equipo que generó el código.

## Desarrollo

Requiere Rust estable, Node.js 24 y las [dependencias de Tauri](https://v2.tauri.app/start/prerequisites/) de tu sistema. En Linux se requiere además un servicio de secretos compatible y las bibliotecas de desarrollo de D-Bus.

```sh
npm ci
npm test
npm start
```

Para generar el paquete en el sistema de destino:

```sh
npm run tauri build
```

Para generar solo la aplicación en macOS: `npm run tauri build -- --bundles app`. Se guarda en `src-tauri/target/release/bundle/macos/DirectLink.app`.

## Publicar una versión

Actualiza la versión en `package.json`, `src-tauri/Cargo.toml` y `src-tauri/tauri.conf.json`, regenera ambos archivos de bloqueo y confirma los cambios en Git. Sube `main` y una etiqueta `vX.Y.Z` con la misma versión. `.github/workflows/release.yml` compila Windows x64 (EXE y MSI), macOS universal (DMG) y Linux x64 (DEB, RPM y AppImage). Tras verificar los seis archivos, publica el release y `SHA256SUMS.txt`. Para repetir una compilación manualmente selecciona la etiqueta en Actions.

## Alcance de esta versión

Transferencias individuales, con bloques secuenciales de 4 MiB validados mediante BLAKE3. Máximo 160 000 bloques (625 GiB por archivo). El destino debe admitir enlaces físicos, como APFS o NTFS. Los contactos y el historial se mantienen en un único registro cifrado, pensado para uso personal. Sin sincronización de contactos, grupos, envío de carpetas ni límites de velocidad configurables.

Las pruebas usan dos nodos Iroh reales en un único host, con claves de prueba y bases temporales. Cubren autorización, chat, rechazo de una clave de base incorrecta, cierre de conexión durante una descarga, recuperación automática y reinicio del receptor.
