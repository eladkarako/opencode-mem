::@echo off
chcp 65001 1>nul 2>nul
set "LANG=en_US.UTF-8"
set "LANGUAGE=en_US"
set "LC_CTYPE=en_US.UTF-8"
set "LC_NUMERIC=en_US.UTF-8"
set "LC_TIME=en_US.UTF-8"
set "LC_COLLATE=en_US.UTF-8"
set "LC_MONETARY=en_US.UTF-8"
set "LC_MESSAGES=en_US.UTF-8"
set "LC_PAPER=en_US.UTF-8"
set "LC_NAME=en_US.UTF-8"
set "LC_ADDRESS=en_US.UTF-8"
set "LC_TELEPHONE=en_US.UTF-8"
set "LC_MEASUREMENT=en_US.UTF-8"
set "LC_IDENTIFICATION=en_US.UTF-8"
set "LC_ALL=en_US.UTF-8"
set "TZ=UTC"

pushd "%~sdp0"

::cargo doc --verbose --no-deps --document-private-items --message-format human --color always --release --open
cargo doc --verbose --no-deps --document-private-items --message-format human --color always --release --open

mkdir "target\doc"

copy /y "resources\doc\index.html"    "target\doc\index.html"
copy /y "resources\doc\.nojekyll"     "target\doc\.nojekyll"
copy /y "resources\logos\app.ico"     "target\doc\favicon.ico"


pause
pause