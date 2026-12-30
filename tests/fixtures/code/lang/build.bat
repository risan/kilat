@echo off
rem hello
:start
if "%1"=="" goto end
for %%i in (*.txt) do echo %%i %PATH% %~dp0
set X=1
